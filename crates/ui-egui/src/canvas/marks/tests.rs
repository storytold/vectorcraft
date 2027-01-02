//! The marks on the art: the memos, the gates and the placed marks, read from [`marks_of`].

use super::*;
use serde_json::json;
use vectorcraft_engine::Session;

include!("../../tests/support/canvas/marks/tests.rs");

/// An upright view of 800 × 600 points on the document's middle at zoom 1.
fn view() -> CanvasView {
    CanvasView::new(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)), Point::new(200.0, 150.0), 1.0)
}

fn text(app: &mut VectorcraftApp, x: i64, y: i64, text: &str) -> NodeId {
    NodeId(app.session.execute("text.create", &json!({"x": x, "y": y, "text": text})).unwrap()["id"].as_u64().unwrap())
}

/// The memo's marks of `ids`, in order.
fn kept_hidden(app: &VectorcraftApp, ids: &[NodeId]) -> Vec<Arc<Vec<PlacedMark>>> {
    ids.iter().map(|id| app.canvas.hidden_chars.marks[id].1.clone()).collect()
}

/// Passes until the fonts and the hyphenation exceptions (which other tests change) stay the same
/// between two of them: the memo then holds what one pass laid out.
fn settled(app: &mut VectorcraftApp, view: &CanvasView, ids: &[NodeId]) -> Vec<Arc<Vec<PlacedMark>>> {
    (0..100)
        .find_map(|_| {
            marks_of(app, view);
            let (inputs, before) = (app.canvas.hidden_chars.inputs, kept_hidden(app, ids));
            marks_of(app, view);
            let after = kept_hidden(app, ids);
            (app.canvas.hidden_chars.inputs == inputs && before.iter().zip(&after).all(|(a, b)| Arc::ptr_eq(a, b))).then_some(after)
        })
        .expect("the fonts settle")
}

/// An unchanged type object keeps its memo entry; an edit lays out only the object edited; a zoom
/// reuses the entries (the marks are in document points); a new font generation lays everything out.
/// Other tests change the fonts while this one runs, so the edit and the zoom are tried again on a
/// new document until the fonts stay the same from the settled pass through the edited one to the
/// zoomed one.
#[test]
fn hidden_characters_lay_out_only_type_that_changed() {
    let zoomed = CanvasView::new(view().rect, Point::new(100.0, 100.0), 2.0);
    let (mut app, ids, before, after, zoom) = (0..100)
        .find_map(|_| {
            let mut app = app();
            let ids = [text(&mut app, 20, 40, "a b\nc d"), text(&mut app, 20, 160, "e f")];
            app.ui.view.hidden_chars = true;
            let before = settled(&mut app, &view(), &ids);
            let inputs = app.canvas.hidden_chars.inputs;
            app.session.execute("text.setText", &json!({"id": ids[1].0, "text": "e f g"})).unwrap();
            marks_of(&mut app, &view());
            let edited = app.canvas.hidden_chars.inputs == inputs;
            let after = kept_hidden(&app, &ids);
            marks_of(&mut app, &zoomed);
            let zoom = kept_hidden(&app, &ids);
            (edited && app.canvas.hidden_chars.inputs == inputs).then_some((app, ids, before, after, zoom))
        })
        .expect("the fonts settle");
    assert!(Arc::ptr_eq(&before[0], &after[0]), "the object not edited is not laid out again");
    assert!(!Arc::ptr_eq(&before[1], &after[1]), "the edited object is");
    assert!(zoom.iter().zip(&after).all(|(a, b)| Arc::ptr_eq(a, b)), "a zoom lays out no type");
    app.canvas.hidden_chars.inputs ^= 1;
    marks_of(&mut app, &view());
    assert!(kept_hidden(&app, &ids).iter().zip(&after).all(|(a, b)| !Arc::ptr_eq(a, b)), "other fonts lay all type out again");
}

/// A change of the Language packs lays the hidden characters of every type object out again, and the type in the documents
/// of every session, so the test runs in a process of its own. The end of the installed fonts' scan does the same, so
/// the change is tried again until the fonts stay the same around it.
#[test]
fn hidden_characters_are_laid_out_again_when_the_language_packs_change() {
    if !crate::testing::in_own_process("canvas::marks::tests::hidden_characters_are_laid_out_again_when_the_language_packs_change") {
        return;
    }
    use vectorcraft_text::{FontDb, hyphen::change_language_packs, hyphenation_exceptions, layout_inputs};
    let others = || (FontDb::global().generation(), hyphenation_exceptions());
    let mut app = app();
    let ids = [text(&mut app, 20, 40, "a b"), text(&mut app, 20, 160, "e f")];
    app.ui.view.hidden_chars = true;
    let (before, after) = (0..100)
        .find_map(|_| {
            let was = others();
            let before = settled(&mut app, &view(), &ids);
            let settled_now = app.canvas.hidden_chars.inputs == layout_inputs();
            change_language_packs(|| ());
            marks_of(&mut app, &view());
            let after = kept_hidden(&app, &ids);
            (settled_now && others() == was).then_some((before, after))
        })
        .expect("the fonts settle");
    for (i, (before, after)) in before.iter().zip(&after).enumerate() {
        assert!(!Arc::ptr_eq(before, after), "object {i} is laid out again");
    }
}

/// Type partly or wholly in a turned view is placed; type wholly outside it is neither placed nor kept.
#[test]
fn hidden_characters_skip_type_outside_a_rotated_view() {
    let mut app = app();
    let ids = [text(&mut app, 20, 60, "a b"), text(&mut app, 3000, 3000, "c d")];
    app.ui.view.hidden_chars = true;
    let turned = view().rotation(45.0);
    let m = marks_of(&mut app, &turned);
    assert!(!m.hidden.is_empty());
    assert!(m.hidden.iter().all(|p| p.at.x < 1000.0), "{:?}", m.hidden);
    assert!(app.canvas.hidden_chars.marks.contains_key(&ids[0]) && !app.canvas.hidden_chars.marks.contains_key(&ids[1]));
}

/// A text holding each hidden character gets each kind of mark once.
#[test]
fn hidden_characters_get_every_kind_of_mark() {
    let mut app = app();
    text(&mut app, 20, 60, "a b\tc\u{00A0}d\u{202F}e\u{2003}f\u{00AD}g\u{2028}h\ni");
    app.ui.view.hidden_chars = true;
    let m = marks_of(&mut app, &view());
    use HiddenMark::*;
    for kind in [Space, Tab, NoBreakSpace, NarrowNoBreakSpace, FixedSpace, DiscretionaryHyphen, LineBreak, ParagraphEnd, StoryEnd] {
        assert_eq!(m.hidden.iter().filter(|p| p.mark == kind).count(), 1, "{kind:?} in {:?}", m.hidden);
    }
}

/// Turning Show Hidden Characters off drops the memo's text nodes, and so does closing the document.
#[test]
fn hidden_characters_off_and_a_closed_document_release_the_text_nodes() {
    let mut app = app();
    let id = text(&mut app, 20, 60, "one\ttwo\u{00A0}x\nthree\u{2028}four");
    app.ui.view.hidden_chars = true;
    let count = |app: &VectorcraftApp| {
        let children = app.session.active().unwrap().doc.layers[0].children().unwrap();
        Arc::strong_count(children.iter().find(|n| n.id == id).unwrap())
    };
    marks_of(&mut app, &view());
    let held = count(&app);
    assert!(app.canvas.text_nodes.list.is_some(), "the list of the text objects is kept");
    app.ui.view.hidden_chars = false;
    marks_of(&mut app, &view());
    assert!(app.canvas.hidden_chars.marks.is_empty() && count(&app) < held, "off: no node is kept");
    assert!(app.canvas.text_nodes.list.is_none(), "off: no list of the text objects is kept");
    app.ui.view.hidden_chars = true;
    marks_of(&mut app, &view());
    assert_eq!(app.canvas.hidden_chars.marks.len(), 1);
    app.session.execute("file.close", &json!({})).unwrap();
    marks_of(&mut app, &view());
    assert!(app.canvas.hidden_chars.marks.is_empty(), "no node of the closed document is kept");
    assert!(app.canvas.text_nodes.list.is_none(), "no list of the closed document's text objects is kept");
}

/// A window shows the marks of its own document while another document is current: the hidden characters of its type and
/// its print tiles. The document that is not current keeps memos of its own, which go when it closes. Draw Inside's arms
/// belong to the edit in the current document.
#[test]
fn a_window_shows_the_marks_of_its_own_document() {
    let _fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let mut app = app();
    text(&mut app, 20, 60, "one two");
    app.session.active_mut().unwrap().print_tiling = true;
    let first = crate::doc_windows::current(&app).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 90, "height": 60})).unwrap()["id"].as_u64().unwrap());
    let second = crate::doc_windows::current(&app).unwrap();
    assert_ne!(first.0, second.0);
    app.run("window.arrange.floatInWindow", json!({"index": first.0})).unwrap();
    app.run("document.activate", json!({"index": second.0})).unwrap();
    app.ui.view.hidden_chars = true;
    app.session.draw_mode = vectorcraft_engine::DrawMode::Inside;
    app.session.draw_inside = Some(id);
    let shown = |app: &mut VectorcraftApp, win: Win| {
        let mut marks = Marks::default();
        with_memos_of(app, win, |app| marks = marks_in(app, &view(), win));
        (!marks.hidden.is_empty(), !marks.tiles.is_empty(), !marks.arms.is_empty())
    };
    assert_eq!(shown(&mut app, first), (true, true, false), "the first document's window");
    assert_eq!(shown(&mut app, second), (false, false, true), "the current document's window");
    let kept = |app: &VectorcraftApp| app.canvas.pane_memos.values().next().unwrap().print_tiling.as_ref().unwrap().1.clone();
    let tiles = kept(&app);
    shown(&mut app, first);
    assert!(Arc::ptr_eq(&tiles, &kept(&app)), "the first document's print tiles are kept from pass to pass");
    assert!(app.canvas.print_tiling.is_none(), "the current document has no print tiles");
    app.session.execute("file.close", &json!({"index": first.0})).unwrap();
    let left = crate::doc_windows::current(&app).unwrap();
    shown(&mut app, left);
    assert!(app.canvas.pane_memos.is_empty(), "the closed document's memos are dropped");
}

/// The memos of a pane go when its document becomes the current one or has no window left to show it.
#[test]
fn a_document_without_a_pane_keeps_no_pane_memos() {
    let mut app = app();
    let first = crate::doc_windows::current(&app).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let second = crate::doc_windows::current(&app).unwrap();
    let draw = |app: &mut VectorcraftApp, win: Win| with_memos_of(app, win, |app| _ = marks_in(app, &view(), win));
    let uids = |app: &VectorcraftApp| app.canvas.pane_memos.keys().copied().collect::<Vec<_>>();
    let uid = |app: &VectorcraftApp, win: Win| app.session.documents()[win.0].uid;
    app.run("window.arrange.floatInWindow", json!({"index": first.0})).unwrap();
    app.run("document.activate", json!({"index": second.0})).unwrap();
    draw(&mut app, first);
    draw(&mut app, second);
    assert_eq!(uids(&app), [uid(&app, first)], "the floating window shows a pane");
    app.run("document.activate", json!({"index": first.0})).unwrap();
    draw(&mut app, second);
    draw(&mut app, first);
    assert_eq!(uids(&app), [uid(&app, second)], "the main window shows a pane behind the floating current document");
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    draw(&mut app, first);
    assert!(uids(&app).is_empty(), "the second document is only under its tab");
}

/// Two windows of one document that show different type each keep the hidden characters and the spelling lines of their
/// own type from pass to pass, while another document is current and while one of the two windows is.
#[test]
fn windows_of_one_document_keep_the_marks_of_the_type_each_shows() {
    type Laid = (NodeId, Arc<Vec<PlacedMark>>, Underlines);
    let mut app = app();
    let ids = [text(&mut app, 20, 60, "qzxv one"), text(&mut app, 3000, 60, "qzxv two")];
    app.run("window.newWindow", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    app.ui.view.hidden_chars = true;
    app.ui.view.auto_spell_check = true;
    let mut far = view();
    far.center.x += 2980.0;
    let shown = [((0, 1), view()), ((0, 2), far)];
    let uid = app.session.documents()[0].uid;
    // The marks window `win` keeps, with the inputs they were laid out with: other tests change the fonts.
    let kept = |app: &VectorcraftApp, win: Win| -> (Vec<Laid>, _) {
        let (hidden, spelling) = if crate::doc_windows::current(app) == Some(win) {
            (&app.canvas.hidden_chars, &app.canvas.spelling)
        } else {
            let memos = &app.canvas.window_memos[&(uid, win.1)];
            (&memos.hidden_chars, &memos.spelling)
        };
        let laid = hidden.marks.iter().map(|(id, (_, marks))| (*id, marks.clone(), spelling.lines[id].1.clone())).collect();
        (laid, (hidden.inputs, spelling.inputs.clone()))
    };
    let pass = |app: &mut VectorcraftApp| {
        for (win, view) in &shown {
            with_memos_of(app, *win, |app| _ = marks_in(app, view, *win));
        }
        shown.map(|(win, _)| kept(app, win))
    };
    for current in [1, 0] {
        app.run("document.activate", json!({"index": current})).unwrap();
        let (before, after) = (0..100)
            .find_map(|_| {
                let (before, after) = (pass(&mut app), pass(&mut app));
                before.iter().zip(&after).all(|(a, b)| a.1 == b.1).then_some((before, after))
            })
            .expect("the fonts settle");
        for (window, (before, after)) in before.iter().zip(&after).enumerate() {
            let [(was, hidden, lines)] = &before.0[..] else { panic!("window {window} keeps the marks of one text object") };
            let [(now, hidden_now, lines_now)] = &after.0[..] else { panic!("window {window} keeps the marks of one text object") };
            assert_eq!([*was, *now], [ids[window]; 2], "document {current} current: the text object of window {window}");
            assert!(Arc::ptr_eq(hidden, hidden_now), "document {current} current: window {window} keeps its hidden characters");
            assert!(Arc::ptr_eq(lines, lines_now), "document {current} current: window {window} keeps its spelling lines");
        }
    }
}

/// The type in a pane is laid out with its own document's composite fonts, not with the ones of the same name in the
/// current document.
#[test]
fn a_pane_places_its_marks_with_its_own_composite_fonts() {
    const FAMILY: &str = "Canvas Marks Pane Composite Font";
    let font = |size| json!({"name": FAMILY, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Source Sans 3", "size": size}}});
    let db = vectorcraft_text::FontDb::global();
    let fonts = |app: &VectorcraftApp| app.session.active().unwrap().doc.composite_fonts.clone();
    let mut app = app();
    app.ui.view.auto_spell_check = true;
    app.run("type.compositeFonts.set", json!({"fonts": [font(50)]})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 90, "text": "qzxv", "font": FAMILY, "size": 40})).unwrap();
    let own = fonts(&app);
    let first = crate::doc_windows::current(&app).unwrap();
    let current = {
        let _lent = db.lend_document_composite_fonts(&own);
        marks_of(&mut app, &view()).spelling
    };
    assert!(!current.is_empty(), "the unknown word is underlined");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("type.compositeFonts.set", json!({"fonts": [font(150)]})).unwrap();
    let _lent = db.lend_document_composite_fonts(&fonts(&app));
    let mut pane = vec![];
    with_memos_of(&mut app, first, |app| pane = marks_in(app, &view(), first).spelling);
    assert_eq!(pane, current, "the pane's underline is as long as the word in its document's font");
}

/// Closing the last document drops the memos' text nodes on the canvas's next frame, whether it
/// shows the Home screen or, with Show The Home Screen When No Documents Are Open off, an empty window.
#[test]
fn a_canvas_frame_without_a_document_releases_the_text_nodes() {
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))), ..Default::default() };
        crate::testing::part_frame(app, &ctx, raw, crate::canvas::show);
    };
    for home in [true, false] {
        let mut app = app();
        app.session.execute("prefs.set", &json!({"key": "showHomeScreen", "value": home})).unwrap();
        text(&mut app, 20, 60, "one\ttwo qzxv\nthree");
        app.ui.view.hidden_chars = true;
        app.ui.view.auto_spell_check = true;
        frame(&mut app);
        assert!(app.canvas.text_nodes.list.is_some() && !app.canvas.hidden_chars.marks.is_empty(), "home {home}: the canvas keeps the memos");
        app.session.execute("file.close", &json!({})).unwrap();
        assert_eq!(crate::menus::home_showing(&app), home);
        frame(&mut app);
        assert!(app.canvas.text_nodes.list.is_none(), "home {home}: no list of the closed document's text objects is kept");
        assert!(app.canvas.hidden_chars.marks.is_empty(), "home {home}: no hidden-character marks of the closed document are kept");
        assert!(app.canvas.spelling.lines.is_empty(), "home {home}: no spelling marks of the closed document are kept");
    }
}

/// `paths` small rectangles and three point type objects with hidden characters and words no
/// dictionary knows: the first on the first layer, the second in a group on that layer and the
/// third on a second layer. Show Hidden Characters and Auto Spell Check are on. Returns the type
/// objects, the group and the second layer.
fn type_among_paths(paths: usize) -> (VectorcraftApp, [NodeId; 3], NodeId, NodeId) {
    let mut app = app();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    let path = id(app.session.execute("shape.rectangle", &json!({"x": 300, "y": 250, "width": 5, "height": 5})).unwrap());
    {
        let st = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let template = doc.node(path).unwrap().clone();
        let more: Vec<_> = (1..paths)
            .map(|_| {
                let mut p = template.clone();
                p.id = doc.alloc_id();
                Arc::new(p)
            })
            .collect();
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().extend(more);
        doc.drop_lookup_cache();
    }
    let a = text(&mut app, 20, 40, "one\ttwo\u{00A0}the\nthree\u{2028}four");
    let b = text(&mut app, 20, 110, "Qzvbtrw the\u{2003}cat");
    app.session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let group = id(app.session.execute("object.group", &json!({})).unwrap());
    let layer = id(app.session.execute("layer.new", &json!({})).unwrap());
    let c = text(&mut app, 20, 180, "Zvqtrbx the\u{202F}cat\n");
    assert_eq!(app.session.active().unwrap().doc.layers.iter().find(|l| l.id == layer).and_then(|l| l.children()).map(|c| c.len()), Some(1));
    app.ui.view.hidden_chars = true;
    app.ui.view.auto_spell_check = true;
    (app, [a, b, c], group, layer)
}

/// The list of text objects Show Hidden Characters and Auto Spell Check last drew over.
fn listed_type(app: &VectorcraftApp) -> TextList {
    app.canvas.text_nodes.list.as_ref().map(|(_, l)| l.clone()).unwrap()
}

/// Show Hidden Characters and Auto Spell Check find the type among the document's other objects
/// once for each revision, in one list both draw from: passes that change nothing draw from the
/// same list, and draw the marks and lines a pass drawing from a new list draws. The list holds the
/// visible type in `Document::walk` order.
#[test]
fn hidden_characters_and_auto_spell_check_share_one_list_of_the_type() {
    let (mut app, ids, _, _) = type_among_paths(2_000);
    let mut walked = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) && n.visible {
            walked.push(n.id);
        }
    });
    assert_eq!(walked.len(), 3);
    let first = marks_of(&mut app, &view());
    let list = listed_type(&app);
    assert_eq!(list.iter().map(|n| n.id).collect::<Vec<_>>(), walked);
    assert!(list.iter().all(|n| ids.contains(&n.id)), "only type");
    assert_eq!(first.spelling.len(), 2, "{:?}", first.spelling);
    for _ in 0..3 {
        let m = marks_of(&mut app, &view());
        assert_eq!((m.hidden, m.spelling), (first.hidden.clone(), first.spelling.clone()));
        assert!(Arc::ptr_eq(&list, &listed_type(&app)), "a pass that changes nothing lists no type");
    }
    app.canvas.text_nodes = TextNodes::default();
    app.canvas.hidden_chars = HiddenChars::default();
    app.canvas.spelling = SpellingMarks::default();
    let again = marks_of(&mut app, &view());
    assert_eq!((again.hidden, again.spelling), (first.hidden, first.spelling), "the marks and lines drawn from a new list");
    assert!(!Arc::ptr_eq(&list, &listed_type(&app)));
}

/// Auto Spell Check alone keeps the list too, and turning it off drops it.
#[test]
fn auto_spell_check_alone_keeps_the_list_of_the_type() {
    let (mut app, _, _, _) = type_among_paths(10);
    app.ui.view.hidden_chars = false;
    assert_eq!(marks_of(&mut app, &view()).spelling.len(), 2);
    let list = listed_type(&app);
    marks_of(&mut app, &view());
    assert!(Arc::ptr_eq(&list, &listed_type(&app)), "kept while Auto Spell Check draws");
    app.ui.view.auto_spell_check = false;
    marks_of(&mut app, &view());
    assert!(app.canvas.text_nodes.list.is_none(), "dropped with both off");
}

/// The list follows the document: a new text object, an edit, Undo, Redo and a switch to another
/// document each list the type again, and the marks are those of the type the document holds.
#[test]
fn the_list_of_type_follows_edits_undo_redo_and_the_active_document() {
    let (mut app, ids, _, _) = type_among_paths(50);
    // Each listed object's id and node.
    let nodes = |app: &VectorcraftApp| listed_type(app).iter().map(|n| (n.id, Arc::as_ptr(n))).collect::<Vec<_>>();
    // The nonbreaking spaces marked in `id`.
    let no_breaks =
        |app: &VectorcraftApp, id: NodeId| app.canvas.hidden_chars.marks[&id].1.iter().filter(|p| p.mark == HiddenMark::NoBreakSpace).count();
    marks_of(&mut app, &view());
    let first = nodes(&app);
    assert_eq!(first.len(), 3);
    let added = text(&mut app, 200, 40, "g h");
    marks_of(&mut app, &view());
    let with_new = nodes(&app);
    assert_eq!(with_new.len(), 4);
    assert!(with_new.iter().any(|(id, _)| *id == added), "the new object");
    assert!(app.canvas.hidden_chars.marks.contains_key(&added), "has marks");
    app.session.execute("text.setText", &json!({"id": ids[0].0, "text": "x\ty"})).unwrap();
    marks_of(&mut app, &view());
    let edited = nodes(&app);
    let node_of = |list: &[(NodeId, *const Node)], id| list.iter().find(|(i, _)| *i == id).map(|(_, n)| *n);
    assert_ne!(node_of(&edited, ids[0]), node_of(&with_new, ids[0]), "the edited object's new node");
    assert_eq!(node_of(&edited, ids[1]), node_of(&with_new, ids[1]), "the others' nodes");
    assert_eq!(no_breaks(&app, ids[0]), 0, "the marks of the edited text");
    app.session.execute("edit.undo", &json!({})).unwrap();
    marks_of(&mut app, &view());
    assert_eq!(nodes(&app), with_new, "Undo");
    assert_eq!(no_breaks(&app, ids[0]), 1, "the marks of the text before");
    app.session.execute("edit.redo", &json!({})).unwrap();
    marks_of(&mut app, &view());
    assert_eq!(nodes(&app), edited, "Redo");
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    assert!(marks_of(&mut app, &view()).hidden.is_empty(), "another document: none of the first one's marks");
    assert!(nodes(&app).is_empty() && app.canvas.hidden_chars.marks.is_empty());
    app.session.execute("document.activate", &json!({"index": 0})).unwrap();
    marks_of(&mut app, &view());
    assert_eq!(nodes(&app), edited, "back to the first document");
}

/// Neither overlay draws over type that the canvas does not draw: a hidden text object, or one in
/// a hidden group or layer. Shown again, its marks and lines come back.
#[test]
fn hidden_characters_and_auto_spell_check_leave_out_type_in_hidden_groups_and_layers() {
    let (mut app, [a, b, c], group, layer) = type_among_paths(10);
    let drawn = |app: &mut VectorcraftApp| {
        let m = marks_of(app, &view());
        let mut ids: Vec<_> = app.canvas.hidden_chars.marks.keys().copied().collect();
        ids.sort();
        let mut spelled: Vec<_> = app.canvas.spelling.lines.keys().copied().collect();
        spelled.sort();
        (ids, spelled, m.hidden.len(), m.spelling.len())
    };
    let all = drawn(&mut app);
    assert_eq!((all.0.clone(), all.1.clone(), all.3), (vec![a, b, c], vec![a, b, c], 2));
    app.session.execute("object.setProps", &json!({"ids": [group.0], "visible": false})).unwrap();
    let (ids, spelled, marks, lines) = drawn(&mut app);
    assert_eq!((ids, spelled, lines), (vec![a, c], vec![a, c], 1), "a hidden group");
    assert!(marks < all.2, "fewer marks: {marks} of {}", all.2);
    assert!(listed_type(&app).iter().all(|n| n.id != b), "not listed");
    app.session.execute("object.setProps", &json!({"ids": [group.0], "visible": true})).unwrap();
    assert_eq!(drawn(&mut app), all, "the group shown again");
    app.session.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
    let (ids, spelled, _, lines) = drawn(&mut app);
    assert_eq!((ids, spelled, lines), (vec![a, b], vec![a, b], 1), "a hidden layer");
    app.session.execute("layer.setProps", &json!({"id": layer.0, "visible": true})).unwrap();
    assert_eq!(drawn(&mut app), all, "the layer shown again");
    app.session.execute("object.setProps", &json!({"ids": [a.0], "visible": false})).unwrap();
    let (ids, spelled, _, _) = drawn(&mut app);
    assert_eq!((ids, spelled), (vec![b, c], vec![b, c]), "a hidden text object");
    app.session.execute("object.setProps", &json!({"ids": [a.0], "visible": true})).unwrap();
    assert_eq!(drawn(&mut app), all, "the text object shown again");
}

/// An ignored diagnostic for the marks' cost on a document of many paths and a little type: passes
/// drawing from the kept list, and passes that list the type again each time. There is no timing
/// threshold; run on an idle machine and compare the printed cases.
#[test]
#[ignore = "manual performance diagnostic; no stable timing threshold"]
fn type_marks_on_many_paths_diagnostic() {
    use std::time::Instant;
    const PASSES: usize = 50;
    for paths in [10_000, 100_000] {
        let (mut app, _, _, _) = type_among_paths(paths);
        marks_of(&mut app, &view());
        let t = Instant::now();
        for _ in 0..PASSES {
            marks_of(&mut app, &view());
        }
        let kept = t.elapsed();
        let t = Instant::now();
        for _ in 0..PASSES {
            app.canvas.text_nodes = TextNodes::default();
            marks_of(&mut app, &view());
        }
        let listed = t.elapsed();
        eprintln!("{paths} paths: {:?} a pass from the kept list, {:?} a pass listing the type again", kept / PASSES as u32, listed / PASSES as u32);
    }
}

/// The selected groups' gaps are in their Gap Preview Color, and the list is kept per revision.
#[test]
fn live_paint_gaps_follow_the_selected_groups() {
    let mut app = app();
    let mut groups = vec![];
    for (x, color) in [(0, "#123456"), (150, "#654321")] {
        let anchors = [(0, 0), (100, 0), (100, 100), (0, 100), (0, 2)].map(|(dx, y)| json!({"x": x + dx, "y": y}));
        let p = app.session.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap();
        app.session.execute("select.set", &json!({"ids": [p]})).unwrap();
        let g = app.session.execute("livePaint.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("livePaint.gapOptions", &json!({"id": g, "color": color})).unwrap();
        groups.push(g);
    }
    app.session.execute("select.set", &json!({"ids": [groups[0]]})).unwrap();
    let first = live_paint_gap_overlays(&mut app);
    assert!(!first.is_empty());
    let kept = app.canvas.live_paint_gaps.as_ref().unwrap().1.clone();
    live_paint_gap_overlays(&mut app);
    assert!(Arc::ptr_eq(&kept, &app.canvas.live_paint_gaps.as_ref().unwrap().1), "one revision, one list");
    app.session.execute("select.set", &json!({"ids": [groups[1]]})).unwrap();
    assert_ne!(format!("{first:?}"), format!("{:?}", live_paint_gap_overlays(&mut app)), "the other group's gaps, in its color");
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    assert!(live_paint_gap_overlays(&mut app).is_empty());
}

/// View → Show Curvature Comb: a selected circle of radius 200 gets teeth 10 screen points long at
/// zoom 1 and 5 at zoom 2, where it shows twice as large (within 3%: the circle is made of cubics),
/// and a line through their tips; a compound path gets a comb on each of its paths; nothing
/// selected draws nothing.
#[test]
fn the_curvature_comb_follows_the_selection_and_the_zoom() {
    let mut app = app();
    let id = app.session.execute("shape.ellipse", &json!({"x": 100, "y": 50, "width": 400, "height": 400})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let teeth = |o: &[Overlay], zoom: f64| -> Vec<f64> {
        o.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some(a.distance(*b) * zoom) } else { None }).collect()
    };
    let at_one = teeth(&curvature_comb_overlays(&app, 1.0), 1.0);
    for zoom in [1.0, 2.0] {
        let o = curvature_comb_overlays(&app, zoom);
        let got = teeth(&o, zoom);
        assert_eq!(got.len(), 64, "16 teeth on each of the circle's four segments");
        let want = 2000.0 / (200.0 * zoom);
        assert!(got.iter().all(|t| (t - want).abs() < 0.03 * want), "{zoom}: {got:?}");
        assert!(got.iter().zip(&at_one).all(|(t, one)| (t * zoom - one).abs() < 1e-9), "zoom divides each tooth's screen length");
        assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { .. })).count(), 1, "one line through the tips");
        let Some(Overlay::Path { path, .. }) = o.iter().find(|o| matches!(o, Overlay::Path { .. })) else { panic!("no line through the tips") };
        let ends: Vec<_> = path.elements().iter().filter_map(|e| e.end_point()).collect();
        assert_eq!(ends.first(), ends.last(), "the closed circle's line through the tips closes");
    }
    let other = app.session.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id, other]})).unwrap();
    app.session.execute("object.compoundPath.make", &json!({})).unwrap();
    let o = curvature_comb_overlays(&app, 1.0);
    assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { .. })).count(), 2, "the compound path's two paths");
    assert_eq!(teeth(&o, 1.0).len(), 128);
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    assert!(curvature_comb_overlays(&app, 1.0).is_empty());
    assert!(app.run("view.curvatureComb", json!({"on": true})).is_err(), "it takes no parameters");
    assert!(!app.ui.view.curvature_comb, "a refused call leaves it off");
    assert!(app.run("view.curvatureComb", json!({})).unwrap() == json!(true));
    assert!(app.ui.view.curvature_comb);
    assert!(app.run("view.curvatureComb", json!({})).unwrap() == json!(false));
}

/// A tooth up to a third of the limit keeps its length; a longer one stays under the limit and
/// still grows with the curvature.
#[test]
fn a_curvature_comb_tooth_grows_toward_its_limit() {
    assert_eq!(limited_tooth(5.0, 60.0), 5.0);
    assert_eq!(limited_tooth(20.0, 60.0), 20.0);
    let long = [20.0, 21.0, 40.0, 200.0, 1000.0, 100_000.0].map(|length| limited_tooth(length, 60.0));
    assert!(long.windows(2).all(|w| w[0] < w[1] && w[1] < 60.0), "{long:?}");
    assert_eq!(limited_tooth(f64::INFINITY, 60.0), 60.0);
    assert_eq!(limited_tooth(20.0, 0.0), 0.0);
}

/// The limit comes from the whole subpath: a short bend keeps its teeth when the comb's budget
/// leaves out the segment beside it.
#[test]
fn a_curvature_comb_limit_does_not_depend_on_the_budget() {
    let bend = |x: f64, y: f64, h_in: (f64, f64), h_out: (f64, f64)| {
        let mut a = craft_geom::Anchor::corner(Point::new(x, y));
        (a.h_in, a.h_out) = (Point::new(h_in.0, h_in.1), Point::new(h_out.0, h_out.1));
        a
    };
    let anchors =
        vec![bend(0.0, 0.0, (0.0, 0.0), (0.0, 5.0)), bend(10.0, 10.0, (5.0, 10.0), (10.0, 10.0)), bend(20.0, 10.0, (20.0, 10.0), (100.0, 10.0))];
    let sp = SubPath::new(anchors, false);
    let combed = |budget: usize| {
        let mut teeth = curvature_comb(&sp, 2, COMB_SCALE, budget);
        limit_comb(&sp, &mut teeth, 1.0);
        teeth
    };
    let (all, some) = (combed(4), combed(2));
    assert_eq!((all.len(), some.len()), (4, 2), "the smaller budget leaves out the second segment");
    assert_eq!(all[..2].iter().map(|t| t.tip).collect::<Vec<_>>(), some.iter().map(|t| t.tip).collect::<Vec<_>>());
    assert!(some[0].at.distance(some[0].tip) > COMB_LONGEST_SHARE * 20.0, "the box holds the last anchor's handle");
    assert_eq!([all[2].tip, all[3].tip], [all[2].at, all[3].at], "a straight segment's teeth keep no length");
}

/// The curvature comb of a path that is small on screen, or that has a very tight bend, stays
/// near the path; the tight ends of an ellipse still have longer teeth than its flat sides, and a
/// small path inside a large one in a compound path is limited by its own size.
#[test]
fn the_curvature_comb_stays_near_a_small_path() {
    let mut app = app();
    let ellipse = |app: &mut VectorcraftApp, w: f64, h: f64| {
        let r = app.session.execute("shape.ellipse", &json!({"x": 300.0 - w / 2.0, "y": 300.0 - h / 2.0, "width": w, "height": h}));
        let id = r.unwrap()["id"].as_u64().unwrap();
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        id
    };
    let teeth = |app: &VectorcraftApp, zoom: f64| -> Vec<(Point, f64)> {
        let o = curvature_comb_overlays(app, zoom);
        o.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((*a, a.distance(*b) * zoom)) } else { None }).collect()
    };
    for (w, h) in [(8.0, 8.0), (40.0, 10.0), (400.0, 20.0)] {
        ellipse(&mut app, w, h);
        for zoom in [1.0, 4.0] {
            let got = teeth(&app, zoom);
            let longest = got.iter().map(|(_, t)| *t).fold(0.0, f64::max);
            let limit = COMB_LONGEST.min(COMB_LONGEST_SHARE * w * zoom);
            assert!(longest < limit && longest > 0.5 * limit, "{w} × {h} at {zoom}: {longest} of {limit}");
            let o = curvature_comb_overlays(&app, zoom);
            let tips: Vec<_> = o.iter().filter_map(|o| if let Overlay::Line { b, .. } = o { Some(*b) } else { None }).collect();
            let Some(Overlay::Path { path, .. }) = o.last() else { panic!("no line through the tips") };
            let line: Vec<_> = path.elements().iter().filter_map(|e| e.end_point()).collect();
            assert_eq!(line[..tips.len()], tips, "the line runs through the shortened teeth's tips");
            if w > h {
                let end = got.iter().max_by(|a, b| a.0.x.total_cmp(&b.0.x)).unwrap().1;
                let side = got.iter().max_by(|a, b| a.0.y.total_cmp(&b.0.y)).unwrap().1;
                assert!(end > side, "{w} × {h} at {zoom}: {end} at the end, {side} on the side");
            }
        }
    }
    let ids = [(400.0, 400.0), (8.0, 8.0)].map(|(w, h)| ellipse(&mut app, w, h));
    app.session.execute("select.set", &json!({"ids": ids})).unwrap();
    app.session.execute("object.compoundPath.make", &json!({})).unwrap();
    let inner: Vec<_> = teeth(&app, 1.0).into_iter().filter(|(at, _)| at.distance(Point::new(300.0, 300.0)) < 10.0).collect();
    assert_eq!(inner.len(), 64, "the small circle's teeth");
    assert!(inner.iter().all(|(_, t)| *t < COMB_LONGEST_SHARE * 8.0), "{inner:?}");
}

/// The heights of the guides of the glyph artboards in `view`.
fn metric_guides_of(app: &mut VectorcraftApp, view: &CanvasView) -> Vec<f64> {
    marks_of(app, view).metric_guides.into_iter().map(|guide| guide.line.0.y).collect()
}

/// View → Show Font Metric Guides is off at first and takes no parameters. The guides cross each glyph artboard from side
/// to side, and those of the active one have names. Trim View and Hide Artboards hide them.
#[test]
fn font_metric_guides_cross_the_glyph_artboards() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app();
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
    app.session.execute("document.addGlyphArtboard", &json!({"character": "x"})).unwrap();
    let metrics = json!({"capHeight": 700});
    app.session.execute("document.setFontSettings", &json!({"family": "Guides", "baseline": 750, "features": {"fontMetrics": metrics}})).unwrap();
    assert!(metric_guides_of(&mut app, &view()).is_empty(), "off at first");
    assert!(app.run("view.fontMetricGuides", json!({"on": true})).is_err(), "it takes no parameters");
    assert_eq!(app.run("view.fontMetricGuides", json!({})).unwrap(), json!(true));
    let everything = CanvasView::new(view().rect, Point::new(400.0, 150.0), 0.5);
    let shown = marks_of(&mut app, &everything).metric_guides;
    let boards: Vec<Rect> = app.session.active().unwrap().doc.artboards.iter().map(|board| board.rect).collect();
    for board in &boards {
        let on_board: Vec<_> = shown.iter().filter(|guide| (guide.line.0.x, guide.line.1.x) == (board.x0, board.x1)).collect();
        let heights: Vec<f64> = on_board.iter().map(|guide| ((guide.line.0.y - board.y0) / board.height() * 1000.0).round()).collect();
        assert_eq!(heights, [750.0, 50.0, 0.0, 1000.0], "baseline, cap height, ascender and descender: {on_board:?}");
        assert!(on_board.iter().all(|guide| guide.line.0.y == guide.line.1.y), "level: {on_board:?}");
    }
    let names: Vec<_> = shown.iter().map(|guide| (guide.name.as_str(), guide.artboard.1.as_str(), guide.active)).collect();
    let (first, second) = names.split_at(4);
    let metrics = ["Baseline", "Cap height", "Ascender", "Descender"];
    let current = crate::doc_windows::current(&app).and_then(|win| crate::doc_windows::view(&app, win)).unwrap().artboard;
    assert_eq!(first, metrics.map(|metric| (metric, "A", current == 0)));
    assert_eq!(second, metrics.map(|metric| (metric, "U+0078", current == 1)));
    let away = CanvasView::new(view().rect, Point::new(9000.0, 150.0), 1.0);
    assert!(metric_guides_of(&mut app, &away).is_empty(), "no artboard is in view");
    app.ui.view.trim_view = true;
    assert!(metric_guides_of(&mut app, &view()).is_empty(), "Trim View");
    app.ui.view.trim_view = false;
    app.ui.view.artboards = false;
    assert!(metric_guides_of(&mut app, &view()).is_empty(), "Hide Artboards");
    assert!(app.canvas.metric_guides.is_none(), "hidden guides are not kept");
}

/// The names on the guides stay on the canvas and off one another, however the view is turned. One without room is left out.
#[test]
fn metric_names_keep_clear_of_one_another() {
    let guide = |y: f64, name: &str| MetricGuide {
        line: (Point::new(0.0, y), Point::new(400.0, y)),
        name: name.into(),
        artboard: (1, "A".into()),
        active: true,
    };
    let other = MetricGuide { active: false, ..guide(150.0, "other artboard") };
    let guides = [guide(240.0, "first"), guide(230.0, "near"), guide(200.0, "far"), other];
    let names = |view: &CanvasView| {
        let placed = placed_names(view, &guides, |_| Vec2::new(60.0, 20.0));
        assert!(placed.iter().all(|(_, place)| view.rect.contains_rect(*place)), "{placed:?}");
        placed.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
    };
    let upright = view();
    assert_eq!(names(&upright), ["first", "far"]);
    let placed = placed_names(&upright, &guides, |_| Vec2::new(60.0, 20.0));
    assert!(placed[0].1.min.y >= upright.to_screen(guides[0].line.0).y, "the name starts at or below its guide");
    assert_eq!(names(&view().rotation(90.0)), ["first"], "40 points apart, and the names are 60 points wide");
    let close = CanvasView::new(view().rect, Point::new(200.0, 215.0), 4.0);
    assert_eq!(names(&close), ["first", "near", "far"], "there is room at a larger zoom");
    let small = CanvasView::new(view().rect, Point::new(200.0, 150.0), 0.1);
    assert!(names(&small).is_empty(), "the guides are shorter than the names");
    let narrow = CanvasView::new(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(50.0, 600.0)), Point::new(200.0, 150.0), 1.0);
    assert!(names(&narrow).is_empty(), "the canvas is narrower than the names");
}

/// The guides are kept from pass to pass. An edit of the font settings, its undo and a new artboard name place them again,
/// and a name that cannot be used for a font hides them.
#[test]
fn font_metric_guides_follow_the_drawing() {
    let mut app = app();
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
    app.ui.view.font_metric_guides = true;
    let baseline = |app: &mut VectorcraftApp| metric_guides_of(app, &view()).first().map(|y| y.round());
    let kept = |app: &VectorcraftApp| app.canvas.metric_guides.as_ref().unwrap().guides.clone();
    assert_eq!(baseline(&mut app), Some(240.0), "800 of 1,000 units on an artboard 300 points high");
    let first = kept(&app);
    marks_of(&mut app, &CanvasView::new(view().rect, Point::new(100.0, 100.0), 2.0));
    assert!(Arc::ptr_eq(&first, &kept(&app)), "another view keeps the guides");
    app.session.execute("document.setFontSettings", &json!({"family": "Guides", "baseline": 500})).unwrap();
    assert_eq!(baseline(&mut app), Some(150.0));
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(baseline(&mut app), Some(240.0), "undone");
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "U+XYZ"})).unwrap();
    app.ui.status.clear();
    assert_eq!(baseline(&mut app), None, "no character has this code");
    assert_eq!(app.ui.status, "Invalid Unicode artboard name.", "the status bar gives the reason");
    app.status("Another message");
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "U+XYZW"})).unwrap();
    assert_eq!(baseline(&mut app), None, "no character has this code either");
    assert_eq!(app.ui.status, "Another message", "a reason is given once");
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "Sketch"})).unwrap();
    assert_eq!(baseline(&mut app), None, "not a glyph artboard");
    assert_eq!(app.ui.status, "Another message");
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "U+XYZ"})).unwrap();
    assert_eq!(baseline(&mut app), None);
    assert_eq!(app.ui.status, "Invalid Unicode artboard name.");
    app.ui.view.font_metric_guides = false;
    assert_eq!(baseline(&mut app), None);
    assert!(app.ui.status.is_empty(), "the reason goes with the guides");
    app.ui.view.font_metric_guides = true;
    assert_eq!(baseline(&mut app), None);
    assert_eq!(app.ui.status, "Invalid Unicode artboard name.");
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
    assert_eq!(baseline(&mut app), Some(240.0));
    assert!(app.ui.status.is_empty());
}

/// One pass of the whole window. → whether it asked for the next one at once.
fn window_pass(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0)));
    let out = crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect, ..Default::default() });
    out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.repaint_delay.is_zero())
}

/// The reason a document has no guides leaves the status bar when no canvas shows that document any more, but a newer
/// message stays. While a pane shows the document, the reason stays.
#[test]
fn a_guide_error_goes_with_its_document() {
    const REASON: &str = "Invalid Unicode artboard name.";
    for newer_message in [None, Some("A newer message")] {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        window_pass(&mut app, &ctx);
        let first = crate::doc_windows::current(&app).unwrap();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let second = crate::doc_windows::current(&app).unwrap();
        app.run("document.activate", json!({"index": first.0})).unwrap();
        app.session.execute("artboard.rename", &json!({"index": 0, "name": "U+XYZ"})).unwrap();
        app.ui.view.font_metric_guides = true;
        window_pass(&mut app, &ctx);
        window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, REASON);
        if let Some(message) = newer_message {
            app.status(message);
        }
        let said = newer_message.unwrap_or(REASON);
        app.run("document.activate", json!({"index": second.0})).unwrap();
        assert_eq!(app.ui.status, said, "the command says nothing");
        window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, newer_message.unwrap_or(""), "the other document has no error");
    }

    let mut app = app();
    let ctx = crate::testing::ui_context();
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "U+XYZ"})).unwrap();
    let first = crate::doc_windows::current(&app).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let second = crate::doc_windows::current(&app).unwrap();
    app.run("window.arrange.floatInWindow", json!({"index": first.0})).unwrap();
    app.run("document.activate", json!({"index": second.0})).unwrap();
    app.ui.view.font_metric_guides = true;
    for pass in 0..3 {
        window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, REASON, "pass {pass}: the floating window shows the document");
    }
    app.ui.screen_mode = 3;
    window_pass(&mut app, &ctx);
    assert!(app.ui.status.is_empty(), "Presentation Mode draws no guides");
    app.ui.screen_mode = 0;
    window_pass(&mut app, &ctx);
    assert_eq!(app.ui.status, REASON, "the guides are missing again");
}

/// With two documents on screen that have no guides, the reason stays while one of them still has none, whether the other
/// one is closed or gets a name that can be used. A newer message stays.
#[test]
fn a_guide_error_stays_while_another_document_has_one() {
    const REASON: &str = "Invalid Unicode artboard name.";
    let rename = |app: &mut VectorcraftApp, win: Win, name: &str| {
        app.run("document.activate", json!({"index": win.0})).unwrap();
        app.session.execute("artboard.rename", &json!({"index": 0, "name": name})).unwrap();
    };
    // A newer message with the text of the reason is not the canvas's to take away.
    let newer = [None, Some("A newer message"), Some(REASON)];
    for (close, newer_message) in newer.into_iter().flat_map(|message| [(true, message), (false, message)]) {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let first = crate::doc_windows::current(&app).unwrap();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let second = crate::doc_windows::current(&app).unwrap();
        app.run("window.arrange.floatInWindow", json!({"index": second.0})).unwrap();
        rename(&mut app, second, "U+XYZ");
        rename(&mut app, first, "U+XYZ");
        app.ui.view.font_metric_guides = true;
        window_pass(&mut app, &ctx);
        window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, REASON);
        assert_eq!(app.canvas.guide_errors.len(), 2, "both documents are on screen");
        if let Some(message) = newer_message {
            app.status(message);
        }
        if close {
            app.session.execute("file.close", &json!({"index": second.0})).unwrap();
        } else {
            rename(&mut app, second, "A");
            app.run("document.activate", json!({"index": first.0})).unwrap();
        }
        for pass in 0..2 {
            window_pass(&mut app, &ctx);
            assert_eq!(app.ui.status, newer_message.unwrap_or(REASON), "close {close}, pass {pass}: the first document has no guides");
        }
        rename(&mut app, first, "A");
        window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, newer_message.unwrap_or(""), "close {close}: no document is without guides");
    }
}

/// The status bar draws before the canvas, so a pass whose canvas sets or clears a message asks for another one.
#[test]
fn a_message_from_the_canvas_asks_for_a_pass_that_shows_it() {
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
    let mut app = app();
    let ctx = crate::testing::ui_context();
    let settle = |app: &mut VectorcraftApp| assert!((0..50).any(|_| !window_pass(app, &ctx)), "the window comes to rest");
    settle(&mut app);
    for (name, status) in [("U+XYZ", "Invalid Unicode artboard name."), ("A", "")] {
        app.session.execute("artboard.rename", &json!({"index": 0, "name": name})).unwrap();
        settle(&mut app);
        // The document is drawn and at rest, so only the message can ask for a pass.
        app.ui.view.font_metric_guides = false;
        settle(&mut app);
        let before = app.ui.status.clone();
        app.ui.view.font_metric_guides = true;
        let again = window_pass(&mut app, &ctx);
        assert_eq!(app.ui.status, status);
        assert_eq!(again, before != status, "{name}");
        app.ui.view.font_metric_guides = false;
        let before = app.ui.status.clone();
        let again = window_pass(&mut app, &ctx);
        assert!(app.ui.status.is_empty());
        assert_eq!(again, !before.is_empty(), "{name}: hidden guides");
    }
}

/// A pane of a document that is not current shows that document's guides, and keeps them from pass to pass.
#[test]
fn a_window_shows_the_metric_guides_of_its_own_document() {
    let mut app = app();
    app.session.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
    let first = crate::doc_windows::current(&app).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let second = crate::doc_windows::current(&app).unwrap();
    app.run("window.arrange.floatInWindow", json!({"index": first.0})).unwrap();
    app.run("document.activate", json!({"index": second.0})).unwrap();
    app.ui.view.font_metric_guides = true;
    let shown = |app: &mut VectorcraftApp, win: Win| {
        let mut guides = 0;
        with_memos_of(app, win, |app| guides = marks_in(app, &view(), win).metric_guides.len());
        guides
    };
    assert!(shown(&mut app, first) > 0, "the first document has a glyph artboard");
    let kept = |app: &VectorcraftApp| app.canvas.pane_memos.values().next().unwrap().metric_guides.as_ref().unwrap().guides.clone();
    let guides = kept(&app);
    assert_eq!(shown(&mut app, second), 0, "the current document has none");
    shown(&mut app, first);
    assert!(Arc::ptr_eq(&guides, &kept(&app)), "the first document's guides are kept");
}

/// Draw Inside's arms: an open rectangle round the object, each arm a third of its side or 16
/// points at most, kept with the object deselected and gone with the mode.
#[test]
fn draw_inside_marks_the_corners_of_its_object() {
    let mut app = app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 120, "height": 90})).unwrap()["id"].as_u64().unwrap();
    let id = NodeId(id);
    assert!(marks_of(&mut app, &view()).arms.is_empty());
    app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
    let arms = marks_of(&mut app, &view()).arms;
    assert_eq!(arms.len(), 8);
    assert!(arms.iter().all(|[a, b]| (a.distance(*b) - 16.0).abs() < 1e-3), "{arms:?}");
    // Outside the object with its stroke.
    let outer = app.session.active().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    let corner = view().to_screen(Point::new(outer.x0 - 4.0, outer.y0 - 4.0));
    assert!(arms.iter().any(|[a, _]| a.distance(corner) < 1e-3), "padded by 4 points");
    app.run("select.set", json!({"ids": []})).unwrap();
    assert_eq!(marks_of(&mut app, &view()).arms.len(), 8, "deselected, the object is still marked");
    let small = inside_arms(&view(), Rect::new(0.0, 0.0, 30.0, 30.0));
    assert!(small.iter().all(|[a, b]| a.distance(*b) < 16.0 && (a.distance(*b) - 38.0 / 3.0).abs() < 1e-3), "a third of a 38-point side");
    app.run("view.drawMode", json!({"mode": "normal"})).unwrap();
    assert!(marks_of(&mut app, &view()).arms.is_empty());
}

/// A document with one point type object of `text` at the top left.
fn spelling_doc(text_: &str) -> (VectorcraftApp, NodeId) {
    let mut app = app();
    let id = text(&mut app, 20, 60, text_);
    app.ui.view.auto_spell_check = true;
    (app, id)
}

fn segments(app: &mut VectorcraftApp) -> usize {
    marks_of(app, &view()).spelling.len()
}

/// One segment under each unknown word, within the type's box, and none for known words.
#[test]
fn auto_spell_check_underlines_the_unknown_words() {
    let (mut app, _) = spelling_doc("the cat sat");
    assert_eq!(segments(&mut app), 0, "every word is known");
    let (mut app, id) = spelling_doc("the Qzvbtrw sat\nZvqtrbx");
    let m = marks_of(&mut app, &view());
    assert_eq!(m.spelling.len(), 2, "{:?}", m.spelling);
    let b = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    let (a, z) = m.spelling[0];
    assert!(a.x > b.x0 + 5.0 && z.x < b.x1 - 5.0 && a.y > b.y0 && a.y <= b.y1, "under the middle word: {a:?}..{z:?} in {b:?}");
    let w = wave(view().to_screen(a), view().to_screen(z));
    assert!(w.windows(2).any(|p| p[0].y != p[1].y), "wavy");
}

/// An edit, Ignore All and Add to Dictionary each change the segments of the next pass.
#[test]
fn auto_spell_check_follows_edits_ignore_all_and_the_dictionary() {
    let _dictionary = crate::testing::custom_dictionary();
    let (mut app, id) = spelling_doc("Wqzxvtr and Pzxqvrt");
    assert_eq!(segments(&mut app), 2);
    app.session.execute("text.setText", &json!({"id": id.0, "text": "Wqzxvtr and Pzxqvrt or Qxzvwtr"})).unwrap();
    assert_eq!(segments(&mut app), 3, "the edit is checked");
    app.session.execute("text.spelling.ignoreAll", &json!({"word": "wqzxvtr"})).unwrap();
    assert_eq!(segments(&mut app), 2, "Ignore All");
    app.session.execute("text.spelling.addWord", &json!({"word": "Pzxqvrt"})).unwrap();
    let after_add = segments(&mut app);
    app.session.execute("text.spelling.removeWord", &json!({"word": "pzxqvrt"})).unwrap();
    assert_eq!(after_add, 1, "Add to Dictionary");
    assert_eq!(segments(&mut app), 2, "deleted from the dictionary again");
}

/// Type with an effect shown, and type inside a hidden object, has no segments.
#[test]
fn auto_spell_check_leaves_out_type_with_effects_and_hidden_type() {
    let (mut app, id) = spelling_doc("Xqzvtrw");
    assert_eq!(segments(&mut app), 1);
    app.session.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.roughen", "params": {"size": 1}})).unwrap();
    assert_eq!(segments(&mut app), 0, "an effect");
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(segments(&mut app), 1, "undone");
    app.session.execute("object.hide", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(segments(&mut app), 0, "hidden");
}

/// Auto Spell Check is a toggle, off at first: off, there are no segments and no node is kept.
#[test]
fn auto_spell_check_is_a_toggle_of_the_canvas_lines() {
    let (mut app, _) = spelling_doc("Yqzvtrx");
    app.ui.view.auto_spell_check = false;
    assert_eq!(segments(&mut app), 0);
    assert_eq!(app.run("edit.autoSpellCheck", json!({})).unwrap(), json!(true));
    assert_eq!(segments(&mut app), 1, "on");
    assert_eq!(app.run("edit.autoSpellCheck", json!({})).unwrap(), json!(false));
    assert_eq!(segments(&mut app), 0, "off");
    assert!(app.canvas.spelling.lines.is_empty(), "no node is kept");
}

/// A document with a placed document whose file is gone, View › Show Missing Links on and its markers
/// inspected → (app, the placed object).
fn missing_placed(name: &str) -> (VectorcraftApp, NodeId) {
    let dir = vectorcraft_testkit::TempDir::new(&format!("marks-{name}"));
    let path = dir.join("placed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&vectorcraft_doc::Document::new(80.0, 40.0))).unwrap();
    let mut app = app();
    let r = app.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [200, 150]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    drop(dir);
    app.run("view.showMissingLinks", json!({"on": true})).unwrap();
    // The synchronous inspection stands in for the link watcher's scan.
    app.run("links.marked", json!({})).unwrap();
    (app, id)
}

/// A missing link is outlined round its box and badged at its corner in any view, turned or zoomed,
/// and nothing is marked once the toggle is off.
#[test]
fn missing_links_are_marked_round_their_box_in_any_view_until_turned_off() {
    let (mut app, id) = missing_placed("follow");
    let bounds = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    for (zoom, rotation) in [(0.25, 0.0), (1.0, 37.0), (8.0, 90.0)] {
        let view = CanvasView::new(view().rect, bounds.center(), zoom).rotation(rotation);
        let m = marks_of(&mut app, &view);
        assert_eq!(m.missing, vec![(view.quad(bounds), view.to_screen(Point::new(bounds.x0, bounds.y0)))], "zoom {zoom}, {rotation}°");
    }
    app.run("view.showMissingLinks", json!({"on": false})).unwrap();
    assert!(marks_of(&mut app, &view()).missing.is_empty());
}

/// The slices the canvas keeps, after one pass. They are the ones `slice.list` gives.
fn kept_slices(app: &mut VectorcraftApp) -> Arc<Vec<vectorcraft_doc::SliceArea>> {
    marks_of(app, &view());
    let kept = app.canvas.slices.as_ref().unwrap().1.clone();
    assert_eq!(*kept, vectorcraft_render::encode::slice_layout(&app.session.active().unwrap().doc));
    kept
}

/// A line drawn with a 20 pt nib, placed by its bounds, which are 1 pt wide.
fn placed_nib(test: &str) -> (VectorcraftApp, vectorcraft_testkit::TempDir) {
    use vectorcraft_color::{Color, Paint};
    let mut file = vectorcraft_doc::Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&file);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    nib.size = 20.0;
    vectorcraft_brush::store(&mut file, &lib);
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = craft_geom::shapes::line(Point::new(50.0, 40.0), Point::new(50.0, 60.0));
    let (id, layer) = (file.alloc_id(), file.layers[0].id);
    let mut art = Node::path(id, line, look);
    // Each fixture needs distinct file content because parsed reads are shared across tests.
    art.name = Some(test.into());
    file.insert(Some(layer), 0, art).unwrap();
    let dir = vectorcraft_testkit::TempDir::new(test);
    let path = dir.join("nib.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file)).unwrap();

    let mut app = app();
    let place = json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"});
    assert_eq!(app.session.execute("file.place", &place).unwrap()["linked"], true);
    (app, dir)
}

/// With Clip to Artboard off, reading a placed file whose brush art reaches past its box lays the
/// slices out again, in the same document revision.
#[test]
fn the_slices_follow_the_brush_art_of_a_placed_file_once_it_is_read() {
    let (mut app, _dir) = placed_nib("marks-slices-placed");
    app.session.execute("object.slice.create", &json!({"x": 198, "y": 148, "width": 4, "height": 4})).unwrap();
    app.session.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    let left = |slices: &[vectorcraft_doc::SliceArea]| slices.iter().map(|a| a.rect.x0).fold(f64::INFINITY, f64::min);

    // Placing the file read it. Preparing the document with previews only lets the read go, as in
    // a document whose files have not been read yet.
    let doc = app.session.active().unwrap().doc.clone();
    drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
    let unread = kept_slices(&mut app);
    assert!(left(&unread) > 195.0, "the slice and the line's box: {unread:?}");
    drop(doc.with_placed_art());
    let read = kept_slices(&mut app);
    assert!(left(&read) < 192.0, "the nib paints 10 pt left of the line: {read:?}");
}

#[test]
fn print_tiling_follows_the_brush_art_of_a_placed_file_once_it_is_read() {
    print_tiling_follows_placed_nib("marks-print-tiling-placed", false);
}

#[test]
fn print_tiling_follows_hidden_placed_art_when_printing_all_layers() {
    print_tiling_follows_placed_nib("marks-print-tiling-hidden-placed", true);
}

fn print_tiling_follows_placed_nib(test: &str, hidden: bool) {
    let _fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let (mut app, _dir) = placed_nib(test);
    // Keep a visible copy to load the link independently of the print layout under test.
    let source = app.session.active().unwrap().doc.clone();
    if hidden {
        app.session.execute("layer.setProps", &json!({"id": source.layers[0].id.0, "visible": false})).unwrap();
        assert!(!app.session.active().unwrap().doc.layers[0].visible);
    }
    let print_layers = if hidden { "all" } else { "visiblePrintable" };
    app.session
        .execute(
            "print.setup",
            &json!({"settings": {"artboards": "ignore", "scaling": "tileFull", "autoRotate": false, "printLayers": print_layers}}),
        )
        .unwrap();
    app.session.active_mut().unwrap().print_tiling = true;
    let st = app.session.active().unwrap();
    let (doc, revision) = (st.doc.clone(), st.revision);
    // Evict the read made by placement and keep the first layout on the saved preview.
    let before = vectorcraft_doc::placed_document::with_previews(|| {
        drop(source.with_placed_art());
        marks_of(&mut app, &view());
        app.canvas.print_tiling.as_ref().unwrap().1.clone()
    });

    drop(source.with_placed_art());
    marks_of(&mut app, &view());
    assert_eq!(app.session.active().unwrap().revision, revision);
    let after = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    assert_ne!(*before, *after, "the linked brush changes the printed area");
    assert_eq!(*after, vectorcraft_engine::cmd::printtiling::pages(&app.session, &doc).unwrap());
    marks_of(&mut app, &view());
    assert!(Arc::ptr_eq(&after, &app.canvas.print_tiling.as_ref().unwrap().1));
}

/// Installing a plug-in, which can change what the effects of the art draw, lays the slices out
/// again in the same document revision.
#[test]
fn a_plug_in_change_lays_the_slices_out_again() {
    use vectorcraft_plugins::wat as tpl;
    let mut app = app();
    app.session.execute("object.slice.create", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.session.execute("object.slice.clipToArtboard", &json!({"on": false})).unwrap();
    let inputs = |app: &VectorcraftApp| app.canvas.slices.as_ref().unwrap().0.inputs[1];
    let before = kept_slices(&mut app);
    let inputs_before = inputs(&app);
    let id = "test.canvas.slices-again";
    let module = wat::parse_str(tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1)).unwrap();
    app.session.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    let after = kept_slices(&mut app);
    app.session.execute("plugin.remove", &json!({"id": id})).unwrap();
    assert!(!Arc::ptr_eq(&before, &after));
    // The part of the key that counts the plug-ins, not the placed files read meanwhile.
    assert_ne!(inputs_before, inputs(&app));
}

#[test]
fn ppd_tiling_refreshes_after_external_edits_and_failed_reads() {
    let _fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let mut app = app();
    app.session.active_mut().unwrap().print_tiling = true;
    marks_of(&mut app, &view());
    let before = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    marks_of(&mut app, &view());
    assert!(Arc::ptr_eq(&before, &app.canvas.print_tiling.as_ref().unwrap().1));
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    marks_of(&mut app, &view());
    assert!(!Arc::ptr_eq(&before, &app.canvas.print_tiling.as_ref().unwrap().1));

    let dir = vectorcraft_testkit::TempDir::new("vc-marks-ppd");
    let path = dir.join("fixture.ppd");
    let ppd = |width| format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[{width} 800]\"\n");
    std::fs::write(&path, ppd(600)).unwrap();
    app.session.execute("print.setup", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false}})).unwrap();
    app.session.active_mut().unwrap().print_tiling = true;
    let first = marks_of(&mut app, &view()).tile_boxes;
    assert!(!first.is_empty());
    let kept = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    assert_eq!(marks_of(&mut app, &view()).tile_boxes, first);
    assert!(Arc::ptr_eq(&kept, &app.canvas.print_tiling.as_ref().unwrap().1));
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, ppd(900)).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    app.canvas.print_ppd_watch = Default::default(); // Run the next content poll without waiting.
    let changed = marks_of(&mut app, &view()).tile_boxes;
    assert_ne!(changed, first);
    std::fs::remove_file(&path).unwrap();
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    std::fs::write(&path, "*PPD-Adobe: \"4.3\"\n*% no usable page sizes\n").unwrap();
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    let failed = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    let failed_at = app.canvas.print_tiling_failed.unwrap();
    // Keep scheduling time out of the cache-reuse assertion.
    app.canvas.print_tiling_failed = Some(failed_at + std::time::Duration::from_secs(86_400));
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    assert!(Arc::ptr_eq(&failed, &app.canvas.print_tiling.as_ref().unwrap().1), "unchanged failures stay cached");
    app.canvas.print_tiling_failed = Some(failed_at - crate::print::PPD_RETRY);
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    assert!(!Arc::ptr_eq(&failed, &app.canvas.print_tiling.as_ref().unwrap().1), "failed reads retry after the interval");
    std::fs::write(&path, ppd(900)).unwrap();
    assert_eq!(marks_of(&mut app, &view()).tile_boxes, changed);
    std::fs::remove_file(path).unwrap();
}

/// With Clip to Artboard off, the auto slices on the canvas hold the brush art, as `slice.list` gives
/// them. The brush art is not measured again for a selection change or during an interaction: the
/// layout then uses a reach planted in the memo. An edit outside an interaction measures it again.
#[test]
fn auto_slices_hold_brush_art_measured_once_for_each_document() {
    let mut app = app();
    let mut run = |id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50}));
    run("brush.apply", json!({"name": "Charcoal"}));
    run("object.slice.create", json!({"x": 110, "y": 110, "width": 10, "height": 10}));
    run("object.slice.clipToArtboard", json!({"on": false}));
    let list = run("slice.list", json!({}))["slices"].as_array().unwrap().clone();
    let shown = |app: &mut VectorcraftApp| {
        marks_of(app, &view());
        app.canvas.slices.as_ref().unwrap().1.clone()
    };
    let plain = app.session.active().unwrap().doc.slice_layout(vectorcraft_doc::Document::art_bounds);
    let kept = shown(&mut app);
    assert_ne!(*kept, plain, "the brush art reaches past the stroke");
    let listed: Vec<_> = list.iter().map(|v| ["x", "y", "width", "height"].map(|k| v[k].as_f64().unwrap())).collect();
    let on_canvas: Vec<_> = kept.iter().map(|a| [a.rect.x0, a.rect.y0, a.rect.width(), a.rect.height()]).collect();
    assert_eq!(on_canvas, listed);

    // Changes the document as a step of a drag does, without moving the art.
    let step = |app: &mut VectorcraftApp| {
        let st = app.session.active_mut().unwrap();
        Arc::make_mut(&mut st.doc).title.push('x');
        st.revision += 1;
    };
    let right = |layout: &[vectorcraft_doc::SliceArea]| layout.iter().map(|a| a.rect.x1).fold(f64::MIN, f64::max);
    app.session.begin_interaction("Move").unwrap();
    step(&mut app);
    assert_eq!(*shown(&mut app), *kept, "the layout stays when an interaction starts");
    app.canvas.slice_reach.as_mut().unwrap().reach = Some(Rect::new(0.0, 0.0, 999.0, 200.0));
    step(&mut app);
    assert_eq!(right(&shown(&mut app)), 999.0, "a step of an interaction does not measure");
    app.session.commit_interaction().unwrap();
    step(&mut app);
    assert_eq!(right(&shown(&mut app)), right(&kept), "an edit measures again");
}

/// The reach of the slices is kept for one document and one set of inputs, and an interaction in
/// another document does not use it.
#[test]
fn the_reach_of_the_slices_is_kept_for_its_document_and_inputs() {
    let app = app();
    let doc = app.session.active().unwrap().doc.clone();
    let planted = Rect::new(0.0, 0.0, 999.0, 200.0);
    let inputs = [1, 2, 3, 4];
    let mut kept = Some(crate::SliceReach { uid: 7, doc: Arc::downgrade(&doc), inputs, art: None, reach: Some(planted) });
    assert_eq!(slice_reach(&mut kept, 7, &doc, inputs, false), Some(planted), "the same document and inputs");
    assert_eq!(slice_reach(&mut kept, 8, &doc, inputs, true), None, "an interaction in another document uses none of it");
    assert_eq!(kept.as_ref().map(|k| (k.uid, k.reach)), Some((8, None)), "it is measured and kept instead");
    assert_eq!(slice_reach(&mut kept, 7, &doc, [1, 2, 3, 5], false), None, "a file read since: an empty document reaches nowhere");
    let kept = kept.unwrap();
    assert_eq!((kept.reach, kept.inputs), (None, [1, 2, 3, 5]));
}

/// During an interaction the auto slices follow the art, as far past it as the brush art reached
/// before: art dragged inward leaves no slice where it was.
#[test]
fn the_reach_of_the_slices_follows_a_drag() {
    let mut app = app();
    app.session.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 50, "height": 50})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let art = before.art_bounds().unwrap();
    let inputs = [0; 4];
    let mut kept = Some(crate::SliceReach { uid: 7, doc: Arc::downgrade(&before), inputs, art: Some(art), reach: Some(art.inflate(10.0, 10.0)) });
    app.session.execute("object.move", &json!({"dx": -300, "dy": 0})).unwrap();
    let after = app.session.active().unwrap().doc.clone();
    let reach = slice_reach(&mut kept, 7, &after, inputs, true).unwrap();
    let wanted = art.inflate(10.0, 10.0) - craft_geom::Vec2::new(300.0, 0.0);
    assert!((reach.x0 - wanted.x0).abs() < 1e-6 && (reach.x1 - wanted.x1).abs() < 1e-6, "{reach:?}, not {wanted:?}");
    // Nothing was measured for this document: the first step of the interaction measures.
    let measured = slice_reach(&mut kept, 8, &after, inputs, true);
    assert_eq!(measured, vectorcraft_render::encode::slice_reach(&after));
    assert!(measured.is_some());
}

/// During an interaction the auto slices leave out the art of template and hidden layers, as they do
/// before and after it: they follow art dragged over a larger layer of that kind, and cover nothing
/// where its art is all there is.
#[test]
fn the_reach_of_the_slices_during_a_drag_leaves_out_template_and_hidden_layers() {
    for props in [json!({"template": true}), json!({"visible": false})] {
        let mut app = app();
        app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1000, "height": 600})).unwrap();
        let mut set = props.clone();
        set["id"] = json!(app.session.active().unwrap().doc.layers[0].id.0);
        app.session.execute("layer.setProps", &set).unwrap();
        let unshown = app.session.active().unwrap().doc.clone();
        let inputs = [0; 4];
        assert_eq!(slice_reach(&mut None, 7, &unshown, inputs, true), None, "{props}");

        app.session.execute("layer.new", &json!({})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 50, "height": 50})).unwrap();
        let mut kept = None;
        let before = app.session.active().unwrap().doc.clone();
        let settled = slice_reach(&mut kept, 7, &before, inputs, false).unwrap();
        assert!(settled.x0 > 390.0 && settled.x1 < 460.0, "{props}: {settled:?}");
        app.session.execute("object.move", &json!({"dx": 300, "dy": 0})).unwrap();
        let after = app.session.active().unwrap().doc.clone();
        let dragged = slice_reach(&mut kept, 7, &after, inputs, true).unwrap();
        assert!((dragged.x0 - settled.x0 - 300.0).abs() < 1e-6, "{props}: {dragged:?} after {settled:?}");
    }
}

/// Where an effect draws the art away from its object, the reach does not move with the art, so each
/// step of an interaction measures it.
#[test]
fn the_reach_of_the_slices_is_measured_during_a_drag_when_it_does_not_hold_the_art() {
    let mut app = app();
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let inputs = [0; 4];
    // The art was 100 pt wide, and its effect drew the middle 10 pt of it.
    let (was, reach) = (Rect::new(0.0, 0.0, 100.0, 20.0), Rect::new(45.0, 0.0, 55.0, 20.0));
    let mut kept = Some(crate::SliceReach { uid: 7, doc: std::sync::Weak::new(), inputs, art: Some(was), reach: Some(reach) });
    let dragged = slice_reach(&mut kept, 7, &doc, inputs, true);
    assert!(dragged.is_some());
    assert_eq!(dragged, vectorcraft_render::encode::slice_reach(&doc));
}

/// A placed file read during an interaction changes what the slices reach, so the next step measures
/// it, and the steps after that move the new reach with the art.
#[test]
fn the_reach_of_the_slices_is_measured_during_a_drag_when_its_inputs_change() {
    let mut app = app();
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let art = shown_art_bounds(&doc);
    let planted = Rect::new(-500.0, -500.0, 500.0, 500.0);
    let mut kept = Some(crate::SliceReach { uid: 7, doc: std::sync::Weak::new(), inputs: [0; 4], art, reach: Some(planted) });
    assert_eq!(slice_reach(&mut kept, 7, &doc, [0; 4], true), Some(planted), "the same inputs");
    let read = [0, 0, 0, 1];
    let measured = vectorcraft_render::encode::slice_reach(&doc);
    assert_eq!(slice_reach(&mut kept, 7, &doc, read, true), measured, "a file read since");
    let kept = kept.unwrap();
    assert_eq!((kept.inputs, kept.reach), (read, measured));
}

/// The first member of a Shaper group is its source art, which draws nothing, so the bounds of the art
/// shown leave it out.
#[test]
fn the_art_shown_leaves_out_the_source_of_a_shaper_group() {
    let mut app = app();
    for x in [0, 300] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.session.execute("select.all", &json!({})).unwrap();
    let group = app.session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let mut doc = (*app.session.active().unwrap().doc).clone();
    let whole = shown_art_bounds(&doc).unwrap();
    assert!(whole.x0 < 1.0 && whole.x1 > 319.0, "{whole:?}");
    doc.node_mut(NodeId(group)).unwrap().extras_mut().shaper = Some(Default::default());
    let shown = shown_art_bounds(&doc).unwrap();
    assert!(shown.x0 > 290.0 && shown.x1 > 319.0, "without the first member: {shown:?}");
}

/// Targeting a sliced layer shows the layer's slice as selected, not the slice of an object in it.
#[test]
fn a_targeted_layers_slice_shows_as_the_selected_one() {
    let mut app = app();
    let mut rect = |x: i64| {
        let made = app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap();
        made["id"].as_u64().unwrap()
    };
    let object = rect(100);
    rect(200);
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.session.execute("object.slice.make", &json!({"ids": [object]})).unwrap();
    app.session.execute("object.slice.make", &json!({"ids": [layer.0]})).unwrap();
    let number = |app: &VectorcraftApp, id: u64| {
        let layout = vectorcraft_render::encode::slice_layout(&app.session.active().unwrap().doc);
        layout.iter().find(|a| a.id == Some(NodeId(id))).unwrap().number
    };
    app.session.execute("select.set", &json!({"ids": [object]})).unwrap();
    assert_eq!(marks_of(&mut app, &view()).slice_selected, [number(&app, object)]);
    app.session.execute("layer.target", &json!({"id": layer.0})).unwrap();
    assert_eq!(marks_of(&mut app, &view()).slice_selected, [number(&app, layer.0)]);
}

#[test]
fn ppd_tiling_failures_retry_at_bounded_intervals() {
    let _fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let mut app = app();
    app.session.execute("print.setup", &json!({"settings": {"media": "custom", "width": 72, "height": 72, "margin": 100}})).unwrap();
    app.session.active_mut().unwrap().print_tiling = true;
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    let invalid_settings = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    assert!(app.canvas.print_tiling_failed.is_none(), "document errors wait for a settings change");
    assert!(Arc::ptr_eq(&invalid_settings, &app.canvas.print_tiling.as_ref().unwrap().1));
    let dir = vectorcraft_testkit::TempDir::new("vc-failed-marks-ppd");
    let path = dir.join("fixture.ppd");
    std::fs::write(&path, "*PPD-Adobe: \"4.3\"\n*% no usable page sizes\n").unwrap();
    app.session.execute("print.setup", &json!({"settings": {"ppd": {"path": path}}})).unwrap();
    app.session.active_mut().unwrap().print_tiling = true;
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    let failed = app.canvas.print_tiling.as_ref().unwrap().1.clone();
    let failed_at = app.canvas.print_tiling_failed.unwrap();
    // Keep scheduling time out of the cache-reuse assertion.
    app.canvas.print_tiling_failed = Some(failed_at + std::time::Duration::from_secs(86_400));
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    assert!(Arc::ptr_eq(&failed, &app.canvas.print_tiling.as_ref().unwrap().1));
    app.canvas.print_tiling_failed = Some(failed_at - crate::print::PPD_RETRY);
    assert!(marks_of(&mut app, &view()).tile_boxes.is_empty());
    assert!(!Arc::ptr_eq(&failed, &app.canvas.print_tiling.as_ref().unwrap().1));
    std::fs::write(&path, "*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[600 800]\"\n").unwrap();
    assert!(!marks_of(&mut app, &view()).tile_boxes.is_empty(), "changed stamps bypass the failure delay");
    std::fs::remove_file(path).unwrap();
}
