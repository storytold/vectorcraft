//! Drops on the canvas: the effect of each payload, the cross-document symbol, the mesh hit rules and the carry out
//! of the canvas.

use craft::behavior::DropOperation;
use craft_geom::Point;
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_color::{Color, GradientGeom, GradientPaint, Paint};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::library::ItemKind;

use super::{CarriedArt, Dropped, Payload, apply_drop};
use crate::panel_drag::{PanelDrag, SwatchRows};
use crate::panels::brushes::{BrushKey, BrushLibraries};
use crate::panels::graphic_styles::StyleDrag;
use crate::panels::library_panel::{self, LibraryKey, LibraryKind as _};
use crate::panels::symbols::{SymbolKey, SymbolLibraries};
use crate::{VectorcraftApp, canvas};

/// One frame of the canvas inside a central panel. → nothing; the app's view is set by it.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) {
    app.sync_views();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        egui::CentralPanel::default().show(ui, |ui| canvas::show(app, ui));
    });
    out.textures_delta.clear();
}

/// A new 400 × 300 document with the canvas shown once, so the view exists.
fn app_with_canvas() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// Applies `payload` dropped at document point `at` with `op`, at the canvas's zoom.
fn drop_at(app: &mut VectorcraftApp, payload: Payload, at: Point, op: DropOperation) -> Result<(), String> {
    let drop = Dropped { payload, at, zoom: app.canvas_view().unwrap().zoom, op };
    apply_drop(app, &drop)
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

#[test]
fn a_foreign_graphic_style_drop_does_not_apply_a_style_with_the_same_name() {
    let (mut app, ctx) = app_with_canvas();
    let add = |app: &mut VectorcraftApp, x| {
        NodeId(app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    add(&mut app, 20);
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Shared name"})).unwrap();
    let document = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    add(&mut app, 20);
    app.run("paint.setFill", json!({"color": "#ed1c24"})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Shared name"})).unwrap();
    let target = add(&mut app, 200);
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    frame(&mut app, &ctx, vec![]);

    let fill = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    let before = fill(&app);
    let history = undo_len(&app);
    let at = Point::new(250.0, 70.0);
    let payload = Payload::Style(StyleDrag { document, reverts: 0, name: "Shared name".into() });
    for operation in [DropOperation::Move, DropOperation::Copy] {
        drop_at(&mut app, payload.clone(), at, operation).unwrap();
        assert_eq!(fill(&app), before);
        assert_eq!(undo_len(&app), history, "neither kind of foreign drop makes an edit");
    }
}

/// A Libraries panel text item dropped on the canvas is placed centered there, in one undo step;
/// another item dropped there makes no edit.
#[test]
fn a_library_text_item_dropped_on_the_canvas_is_placed_there() {
    let (mut app, _ctx) = app_with_canvas();
    let text = app.run("text.create", json!({"x": 20, "y": 60, "text": "Sale"})).unwrap()["id"].as_u64().unwrap();
    let library = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
    app.run("library.add", json!({"kind": "text", "ids": [text]})).unwrap();
    let n = undo_len(&app);
    let item = |kind| Payload::Panel(PanelDrag::LibraryItem { library: library.clone(), kind, item: "Sale".into() });
    drop_at(&mut app, item(ItemKind::ParaStyle), Point::new(250.0, 200.0), DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n);
    drop_at(&mut app, item(ItemKind::Text), Point::new(250.0, 200.0), DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n + 1);
    let st = app.session.active().unwrap();
    let placed = st.selection.objects[0];
    assert_ne!(placed, NodeId(text));
    let center = st.doc.node(placed).unwrap().visual_bounds().unwrap().center();
    assert!((center.x - 250.0).abs() < 0.01 && (center.y - 200.0).abs() < 0.01, "{center:?}");
}

/// A new library Brand holding `text` as a text item, whose source type is gone. → the drag of that item.
fn text_item(app: &mut VectorcraftApp, text: &str) -> PanelDrag {
    let id = app.run("text.create", json!({"x": 20, "y": 280, "text": text})).unwrap()["id"].as_u64().unwrap();
    let library = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
    let item = app.run("library.add", json!({"kind": "text", "ids": [id]})).unwrap()["name"].as_str().unwrap().to_string();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    PanelDrag::LibraryItem { library, kind: ItemKind::Text, item }
}

/// [`text_item`] of the text Sale, which is its name too.
fn sale_item(app: &mut VectorcraftApp) -> PanelDrag {
    text_item(app, "Sale")
}

/// Runs `command`, which makes one object. → its id.
fn made(app: &mut VectorcraftApp, command: &str, params: serde_json::Value) -> NodeId {
    NodeId(app.run(command, params).unwrap_or_else(|e| panic!("{command}: {e}"))["id"].as_u64().unwrap())
}

/// Point type Hello at (40, 80).
fn hello(app: &mut VectorcraftApp) -> NodeId {
    made(app, "text.create", json!({"x": 40, "y": 80, "text": "Hello", "size": 24}))
}

fn type_of(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::TextObject {
    match app.session.active().unwrap().doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => (**t).clone(),
        other => panic!("{id:?} is not type: {other:?}"),
    }
}

/// The text of the story that type object `id` is part of, and where the text of `id` starts in it.
fn story(app: &VectorcraftApp, id: NodeId) -> (String, usize) {
    let frames = app.session.active().unwrap().doc.story_of(id);
    let (mut text, mut start) = (String::new(), None);
    for frame in frames {
        if frame == id {
            start = Some(text.len());
        }
        text.push_str(&type_of(app, frame).plain_text());
    }
    (text, start.expect("the story holds its own frame"))
}

/// The ends of the caret before byte `byte` of type object `id`, in document points.
fn caret_of(app: &VectorcraftApp, id: NodeId, byte: usize) -> (Point, Point) {
    let t = type_of(app, id);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let (top, bottom) = vectorcraft_text::caret_position(&layout, byte);
    (t.xf * top, t.xf * bottom)
}

/// The document point in the middle of that caret.
fn on_caret(app: &VectorcraftApp, id: NodeId, byte: usize) -> Point {
    let (top, bottom) = caret_of(app, id, byte);
    top.midpoint(bottom)
}

/// A library text dropped on type goes into its text at the character under the pointer, in one undo step that leaves
/// the selection as it is: point type as made, turned and mirrored at twice the size, area type, type on a path and the
/// second frame of threaded text.
#[test]
fn a_library_text_dropped_on_type_goes_in_at_the_character_under_the_pointer() {
    type Make = fn(&mut VectorcraftApp) -> NodeId;
    let cases: [(&str, Make); 6] = [
        ("point type", hello),
        ("turned type", |app| {
            let id = hello(app);
            app.run("select.set", json!({"ids": [id.0]})).unwrap();
            app.run("object.rotate", json!({"angle": 90})).unwrap();
            id
        }),
        ("mirrored type", |app| {
            let id = hello(app);
            app.run("object.transform", json!({"ids": [id.0], "matrix": [-2, 0, 0, 2, 360, 0]})).unwrap();
            id
        }),
        ("area type", |app| made(app, "text.create", json!({"x": 40, "y": 60, "text": "Hello", "size": 24, "area": {"width": 150, "height": 60}}))),
        ("type on a path", |app| {
            let path = made(app, "path.create", json!({"anchors": [{"x": 40, "y": 120}, {"x": 340, "y": 120}]}));
            made(app, "text.createInPath", json!({"path": path.0, "mode": "onPath", "text": "Hello"}))
        }),
        ("threaded type", |app| {
            let area = json!({"width": 120, "height": 40});
            let first = made(app, "text.create", json!({"x": 20, "y": 20, "text": "Hello words. ".repeat(20), "size": 14, "area": area}));
            made(app, "text.thread.add", json!({"from": first.0, "at": [250, 150]}))
        }),
    ];
    for (case, make) in cases {
        let (mut app, _ctx) = app_with_canvas();
        let item = sale_item(&mut app);
        let id = make(&mut app);
        app.run("select.none", json!({})).unwrap();
        let (before, start) = story(&app, id);
        assert_eq!(start > 0, case == "threaded type", "{case}: only a second frame starts inside its story");
        let (n, at) = (undo_len(&app), on_caret(&app, id, 2));
        drop_at(&mut app, Payload::Panel(item), at, DropOperation::Move).unwrap();
        let want = format!("{}Sale{}", &before[..start + 2], &before[start + 2..]);
        assert_eq!(story(&app, id).0, want, "{case}");
        assert_eq!(undo_len(&app), n + 1, "{case}: one undo step");
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "{case}: the selection stays");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(story(&app, id).0, before, "{case}: the undo takes the text out");
    }
}

/// A library text dropped beside type, or on type that a click of the Type tool there does not edit, is placed as an
/// object of its own centered at the drop, in one undo step, and that type keeps its text.
#[test]
fn a_library_text_dropped_where_no_type_takes_it_is_placed_as_an_object() {
    type Prepare = fn(&mut VectorcraftApp);
    let cases: [(&str, Prepare, Option<Point>); 6] = [
        ("beside the type", |_| {}, Some(Point::new(300.0, 220.0))),
        ("locked type", |app| drop(app.run("object.lock", json!({})).unwrap()), None),
        ("hidden type", |app| drop(app.run("object.hide", json!({})).unwrap()), None),
        ("type in a symbol", |app| drop(app.run("symbol.new", json!({"name": "Sign"})).unwrap()), None),
        (
            "type behind other art",
            |app| {
                made(app, "shape.rectangle", json!({"x": 20, "y": 40, "width": 150, "height": 80}));
            },
            None,
        ),
        (
            "type outside the isolated group",
            |app| {
                let ids = [250, 320].map(|x| made(app, "shape.rectangle", json!({"x": x, "y": 200, "width": 40, "height": 40})).0);
                app.run("select.set", json!({"ids": ids})).unwrap();
                app.run("object.group", json!({})).unwrap();
                app.run("object.isolate", json!({})).unwrap();
            },
            None,
        ),
    ];
    for (case, prepare, elsewhere) in cases {
        let (mut app, _ctx) = app_with_canvas();
        let item = sale_item(&mut app);
        let id = hello(&mut app);
        let at = elsewhere.unwrap_or_else(|| on_caret(&app, id, 2));
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        prepare(&mut app);
        let n = undo_len(&app);
        drop_at(&mut app, Payload::Panel(item), at, DropOperation::Move).unwrap();
        assert_eq!(undo_len(&app), n + 1, "{case}: one undo step");
        let placed = app.session.active().unwrap().selection.objects.clone();
        assert_eq!(placed.len(), 1, "{case}: the copy is selected");
        assert_ne!(placed[0], id, "{case}");
        assert_eq!(type_of(&app, placed[0]).plain_text(), "Sale", "{case}");
        let doc = &app.session.active().unwrap().doc;
        let center = doc.node(placed[0]).unwrap().visual_bounds().unwrap().center();
        assert!(center.distance(at) < 0.02, "{case}: {center:?} is not at {at:?}");
        if case != "type in a symbol" {
            assert_eq!(type_of(&app, id).plain_text(), "Hello", "{case}: the type keeps its text");
        }
    }
}

/// A text dropped from a library, or for an item, that is gone says so and changes nothing, on type as beside it.
#[test]
fn a_library_text_that_is_gone_makes_no_edit() {
    let (mut app, _ctx) = app_with_canvas();
    let PanelDrag::LibraryItem { library, .. } = sale_item(&mut app) else { panic!("a library item") };
    let id = hello(&mut app);
    app.run("select.none", json!({})).unwrap();
    let (n, before) = (undo_len(&app), app.session.active().unwrap().doc.clone());
    for at in [on_caret(&app, id, 2), Point::new(300.0, 220.0)] {
        for (library, item) in [(library.as_str(), "Gone"), ("gone", "Sale")] {
            let drag = PanelDrag::LibraryItem { library: library.into(), kind: ItemKind::Text, item: item.into() };
            let said = drop_at(&mut app, Payload::Panel(drag), at, DropOperation::Move).expect_err("the item is gone");
            assert!(said.to_lowercase().contains("gone"), "the message names what is missing: {said}");
            assert_eq!(undo_len(&app), n, "{library} {item} at {at:?}");
            assert_eq!(app.session.active().unwrap().doc, before, "{library} {item} at {at:?}");
        }
    }
}

/// Typing in progress is kept as an undo step of its own before a library text is dropped into the type, at the place
/// the pointer is over in the typed text, and the Type tool's caret goes after the dropped text.
#[test]
fn a_library_text_dropped_during_typing_keeps_the_typing_as_its_own_undo_step() {
    let (mut app, _ctx) = app_with_canvas();
    let item = sale_item(&mut app);
    let id = hello(&mut app);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 0, "caret": 0}));
    let n = undo_len(&app);
    let view = app.view_info();
    app.session.tool_text("Oh ", view).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    assert_eq!(type_of(&app, id).plain_text(), "Oh Hello");
    let at = on_caret(&app, id, 5);
    drop_at(&mut app, Payload::Panel(item), at, DropOperation::Move).unwrap();
    assert_eq!(type_of(&app, id).plain_text(), "Oh HeSalello");
    assert_eq!(undo_len(&app), n + 2, "the typing, then the dropped text");
    assert_eq!(app.session.tool_options()["caret"], json!(9), "the caret is after Sale");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(type_of(&app, id).plain_text(), "Oh Hello");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(type_of(&app, id).plain_text(), "Hello");
}

/// While the Type tool edits the second frame of threaded text, a library text dropped into the first frame moves the
/// tool's caret, or its selection either way round, with the characters around it.
#[test]
fn a_library_text_dropped_in_another_frame_keeps_the_caret_beside_its_characters() {
    for (anchor, caret) in [(5, 5), (2, 7), (7, 2)] {
        let (mut app, _ctx) = app_with_canvas();
        let item = sale_item(&mut app);
        let area = json!({"width": 120, "height": 40});
        let first = made(&mut app, "text.create", json!({"x": 20, "y": 20, "text": "Hello words. ".repeat(20), "size": 14, "area": area}));
        let second = made(&mut app, "text.thread.add", json!({"from": first.0, "at": [250, 150]}));
        app.run("select.set", json!({"ids": [second.0]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": second.0, "anchor": anchor, "caret": caret}));
        let (_, start) = story(&app, second);
        assert!(start > 0, "the first frame holds text");
        let at = on_caret(&app, first, 2);
        drop_at(&mut app, Payload::Panel(item), at, DropOperation::Move).unwrap();
        let options = app.session.tool_options();
        assert_eq!(options["editing"], json!(second.0), "the edit goes on in its frame");
        let place = |k: &str| story(&app, second).1 + options[k].as_u64().unwrap() as usize;
        assert_eq!(place("caret"), start + caret + "Sale".len(), "the caret from {anchor} to {caret}");
        assert_eq!(place("anchor"), start + anchor + "Sale".len(), "the anchor from {anchor} to {caret}");
    }
}

/// Text dropped at the start of a frame, right after characters selected at the end of the frame before it, stays out
/// of that selection: the drop flows back into the frame, which has room for it, and the selection keeps its bytes.
#[test]
fn a_library_text_dropped_right_after_the_selected_characters_stays_out_of_the_selection() {
    let (mut app, _ctx) = app_with_canvas();
    let item = text_item(&mut app, "On ");
    // One line that holds the long word alone, or a few short ones.
    let word = "W".repeat(12);
    let measured = made(&mut app, "text.create", json!({"x": 20, "y": 280, "text": word, "size": 14}));
    let width = app.session.active().unwrap().doc.node(measured).unwrap().visual_bounds().unwrap().width() + 4.0;
    let area = json!({"width": width, "height": 20});
    let first = made(&mut app, "text.create", json!({"x": 20, "y": 20, "text": format!("Hi {word}"), "size": 14, "area": area}));
    let second = made(&mut app, "text.thread.add", json!({"from": first.0, "at": [20, 150]}));
    let frames = |app: &VectorcraftApp| (type_of(app, first).plain_text(), type_of(app, second).plain_text());
    assert_eq!(frames(&app), ("Hi ".to_string(), word.clone()), "the word starts the second frame");
    for (anchor, caret) in [(0, 3), (3, 0)] {
        app.run("select.set", json!({"ids": [first.0]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": first.0, "anchor": anchor, "caret": caret}));
        // On the first character, past the frame's edge.
        let edge = on_caret(&app, second, 0);
        let at = Point::new(edge.x + 1.0, edge.y);
        drop_at(&mut app, Payload::Panel(item.clone()), at, DropOperation::Move).unwrap();
        assert_eq!(frames(&app), ("Hi On ".to_string(), word.clone()), "the drop flows back into the first frame");
        let options = app.session.tool_options();
        assert_eq!((&options["anchor"], &options["caret"]), (&json!(anchor), &json!(caret)), "Hi stays selected");
        app.run("edit.undo", json!({})).unwrap();
    }
}

/// When the characters around the Type tool's caret flow on into a locked frame, the tool goes on editing its frame
/// with the caret at the end of it, and the selection stays.
#[test]
fn a_library_text_dropped_in_another_frame_leaves_the_edit_in_its_frame() {
    let (mut app, _ctx) = app_with_canvas();
    let item = sale_item(&mut app);
    let area = json!({"width": 120, "height": 40});
    let first = made(&mut app, "text.create", json!({"x": 20, "y": 20, "text": "Hello words. ".repeat(20), "size": 14, "area": area}));
    let second = made(&mut app, "text.thread.add", json!({"from": first.0, "at": [250, 80]}));
    let third = made(&mut app, "text.thread.add", json!({"from": second.0, "at": [250, 200]}));
    app.run("select.set", json!({"ids": [third.0]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [second.0]})).unwrap();
    app.select_tool("type");
    let end = type_of(&app, second).plain_text().len();
    app.session.set_tool_option("textSelection", &json!({"editing": second.0, "anchor": end, "caret": end}));
    let at = on_caret(&app, first, 2);
    drop_at(&mut app, Payload::Panel(item), at, DropOperation::Move).unwrap();
    assert!(type_of(&app, first).plain_text().starts_with("HeSale"));
    let options = app.session.tool_options();
    assert_eq!(options["editing"], json!(second.0));
    assert_eq!(options["caret"], json!(type_of(&app, second).plain_text().len()));
    assert_eq!(app.session.active().unwrap().selection.objects, [second]);
}

/// A text dragged from the Libraries panel shows a caret between the characters it goes between while it is over type,
/// turned type included, instead of the mark round the canvas. Beside type it shows that mark and no caret. The release
/// puts the text at the caret, or places a copy.
#[test]
fn a_library_text_held_over_type_shows_the_caret_where_it_goes() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::DropMark;
    use craft::ui::runtime::drag;

    fn library_and_canvas(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.sync_views();
        egui::Panel::top("source panel").exact_size(220.0).show(ui, |ui| crate::panels::libraries::show(app, ui));
        canvas::show(app, ui);
    }

    /// Whether the next frame paints a line between `ends`, in either order.
    fn paints_line(panel: &mut Panel, ends: [Pos2; 2]) -> bool {
        let near = |a: Pos2, b: Pos2| a.distance(b) < 0.5;
        let joins = |a: Pos2, b: Pos2| (near(a, ends[0]) && near(b, ends[1])) || (near(a, ends[1]) && near(b, ends[0]));
        panel.clipped_shapes().iter().any(|(_, shape)| match shape {
            egui::Shape::LineSegment { points: [a, b], .. } => joins(*a, *b),
            egui::Shape::Path(path) => matches!(path.points[..], [a, b] if joins(a, b)),
            _ => false,
        })
    }

    for turned in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        sale_item(&mut app);
        let id = hello(&mut app);
        if turned {
            app.run("select.set", json!({"ids": [id.0]})).unwrap();
            app.run("object.rotate", json!({"angle": 30})).unwrap();
        }
        app.run("select.none", json!({})).unwrap();
        app.ui.libraries_list_view = true;
        let mut panel = Panel::new(app, library_and_canvas);
        let screen = |panel: &Panel, p: Point| panel.app().canvas_view().unwrap().to_screen(p);
        let from = panel.rect("Sale").center();
        let hold = |panel: &mut Panel, p: Point| {
            let to = screen(panel, p);
            panel.drag_hold_between(from, to);
        };
        let ends = |panel: &Panel| {
            let (top, bottom) = caret_of(&panel.app(), id, 2);
            [screen(panel, top), screen(panel, bottom)]
        };
        let n = undo_len(&panel.app());

        let beside = Point::new(300.0, 220.0);
        hold(&mut panel, beside);
        assert!(matches!(drag::mark(panel.ctx()), Some(DropMark::Into(_))), "turned {turned}: beside the type the canvas is marked");
        let caret = ends(&panel);
        assert!(!paints_line(&mut panel, caret), "turned {turned}: no caret beside the type");
        panel.release();
        assert_eq!(undo_len(&panel.app()), n + 1, "turned {turned}: a copy is placed");
        assert_eq!(type_of(&panel.app(), id).plain_text(), "Hello");

        let at = on_caret(&panel.app(), id, 2);
        hold(&mut panel, at);
        assert_eq!(drag::mark(panel.ctx()), Some(DropMark::None), "turned {turned}: the canvas has no mark round it");
        assert!(paints_line(&mut panel, caret), "turned {turned}: the caret shows at {caret:?}");
        panel.release();
        assert_eq!(type_of(&panel.app(), id).plain_text(), "HeSalello", "turned {turned}");
        assert_eq!(undo_len(&panel.app()), n + 2, "turned {turned}: one undo step for each drop");
        assert!(!paints_line(&mut panel, caret), "turned {turned}: the caret goes with the drag");
    }
}

fn drop_dithered_rgb_gradient(app: &mut VectorcraftApp, fill: bool) -> NodeId {
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    let result = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    app.session.fill_active = fill;
    let mut gradient = GradientPaint::new(Default::default());
    gradient.gradient.stops[0].color = Color::rgb8(255, 0, 0);
    gradient.gradient.dither = true;
    let start = undo_len(app);
    let drag = PanelDrag::paint(Paint::Gradient(Box::new(gradient)));
    drop_at(app, Payload::Panel(drag), Point::new(50.0, 50.0), DropOperation::Move).unwrap();
    assert_eq!(undo_len(app), start + 1);
    id
}

#[test]
fn a_gradient_drop_preserves_rgb_stops_and_fill_dither() {
    let (mut app, _ctx) = app_with_canvas();
    let id = drop_dithered_rgb_gradient(&mut app, true);
    let doc = &app.session.active().unwrap().doc;
    let Paint::Gradient(fill) = doc.node(id).unwrap().appearance.fill_paint() else { panic!("expected a gradient fill") };
    assert_eq!(fill.gradient.stops[0].color, Color::rgb8(255, 0, 0));
    assert!(fill.gradient.dither);
}

#[test]
fn a_dithered_gradient_drop_applies_to_a_stroke_without_dither() {
    let (mut app, _ctx) = app_with_canvas();
    let id = drop_dithered_rgb_gradient(&mut app, false);
    let doc = &app.session.active().unwrap().doc;
    let Paint::Gradient(stroke) = &doc.node(id).unwrap().appearance.stroke().unwrap().paint else { panic!("expected a gradient stroke") };
    assert_eq!(stroke.gradient.stops[0].color, Color::rgb8(255, 0, 0));
    assert!(!stroke.gradient.dither);
}

/// Each payload's effect, on art and off it: a style applies to the object hit (Alt adds on top), a paint fills it
/// and leaves the selection (a gradient fits it), an appearance copies unless dropped on its source, a brush strokes
/// the path hit and off art places its art if it has any, a library brush is added and applied in one step, a symbol
/// is placed where it lands (a library's added and placed in one step, on art too), and off art the rest does
/// nothing.
#[test]
fn a_drop_runs_the_effect_of_its_payload() {
    use DropOperation::{Copy, Move};
    let (mut app, _ctx) = app_with_canvas();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let on_b = Point::new(250.0, 70.0);
    let off = Point::new(350.0, 250.0);
    let red = Paint::solid(Color::from_hex("#ed1c24").unwrap());
    let swatch = PanelDrag::Paint { paint: red.clone(), params: json!({"swatch": "Red"}), rows: None, library: None, source: None };
    let n = undo_len(&app);
    drop_at(&mut app, Payload::Panel(swatch.clone()), off, Move).unwrap();
    assert_eq!(undo_len(&app), n, "off art nothing happens");
    drop_at(&mut app, Payload::Panel(swatch), on_b, Move).unwrap();
    assert_eq!(app.session.active().unwrap().doc.node(b).unwrap().appearance.fill_paint(), red);
    assert_eq!(app.session.active().unwrap().selection.objects, [a], "the selection stays");
    let st = app.session.active().unwrap();
    let name = st.doc.graphic_styles[2].name.clone();
    let style = Payload::Style(StyleDrag { document: st.uid, reverts: st.reverts, name: name.clone() });
    drop_at(&mut app, style.clone(), on_b, Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.node(b).unwrap().extras().graphic_style, st.doc.graphic_style(&name).map(|g| g.id));
    let items = st.doc.node(b).unwrap().appearance.items.len();
    drop_at(&mut app, style, on_b, Copy).unwrap();
    let added = app.session.active().unwrap().doc.node(b).unwrap();
    assert!(added.appearance.items.len() > items && added.extras().graphic_style.is_none(), "with Alt the style goes on top, unlinked");
    let fill = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(b).unwrap().appearance.fill_paint();
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    drop_at(&mut app, Payload::Panel(PanelDrag::paint(blue.clone())), on_b, Move).unwrap();
    assert_eq!(fill(&app), blue, "a proxy's paint fills as a swatch does");
    let mut gradient = GradientPaint::new(Default::default());
    gradient.geom = Some(GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), aspect: 1.0, focal: None });
    drop_at(&mut app, Payload::Panel(PanelDrag::paint(Paint::Gradient(Box::new(gradient)))), on_b, Move).unwrap();
    assert!(matches!(fill(&app), Paint::Gradient(g) if g.geom.is_none()), "a gradient fits the object it lands on");
    app.run("transparency.set", json!({"opacity": 40})).unwrap();
    let (document, reverts) = (app.session.active().unwrap().uid, app.session.active().unwrap().reverts);
    let appearance = |source| Payload::Panel(PanelDrag::Appearance { document, reverts, source });
    drop_at(&mut app, appearance(a), on_b, Move).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let (na, nb) = (doc.node(a).unwrap(), doc.node(b).unwrap());
    assert_eq!((&nb.appearance, nb.opacity), (&na.appearance, na.opacity), "the appearance is copied");
    let n = undo_len(&app);
    drop_at(&mut app, appearance(b), on_b, Move).unwrap();
    assert_eq!(undo_len(&app), n, "dropped on its own source: nothing changes");

    let path = NodeId(app.run("path.create", json!({"anchors": [{"x": 50, "y": 200}, {"x": 350, "y": 200}]})).unwrap()["id"].as_u64().unwrap());
    let brush_of = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(path).unwrap().appearance.stroke().and_then(|s| s.brush.clone());
    let uid = app.session.active().unwrap().uid;
    let brush = |name: &str| Payload::Brush(BrushKey { doc: uid, reverts: 0, name: name.into(), group: false });
    let library = |kind: &str, id: &str, name: &str| {
        Payload::Library(LibraryKey { panel: library_panel::panel_id(kind, id), name: name.into(), folder: false })
    };
    let (on_path, empty) = (Point::new(200.0, 200.0), Point::new(200.0, 160.0));
    drop_at(&mut app, brush("Arrow"), on_path, Move).unwrap();
    assert_eq!(brush_of(&app).as_deref(), Some("Arrow"));
    let sparkles = library(BrushLibraries::KIND, "scatter-shapes", "Sparkles");
    let n = undo_len(&app);
    drop_at(&mut app, sparkles.clone(), empty, Move).unwrap();
    assert_eq!(undo_len(&app), n, "off art a library brush does nothing");
    drop_at(&mut app, sparkles, on_path, Move).unwrap();
    assert_eq!(brush_of(&app).as_deref(), Some("Sparkles"));
    assert_eq!(undo_len(&app), n + 1, "a library brush is added and applied in one step");
    let n = undo_len(&app);
    drop_at(&mut app, brush("3 pt. Round"), empty, Move).unwrap();
    assert_eq!(undo_len(&app), n, "a calligraphic brush has no art to place");
    for (i, name) in ["Arrow", "Dots", "Chain"].into_iter().enumerate() {
        let at = Point::new(60.0 + 140.0 * i as f64, 260.0);
        drop_at(&mut app, brush(name), at, Move).unwrap();
        let st = app.session.active().unwrap();
        let [placed] = st.selection.objects.as_slice() else { panic!("{name}: one object selected: {:?}", st.selection.objects) };
        assert!((st.doc.node(*placed).unwrap().geometric_bounds().unwrap().center() - at).hypot() < 0.1, "{name}: its art is centred there");
    }

    let symbol_at = |app: &VectorcraftApp, at: Point| {
        let st = app.session.active().unwrap();
        let placed = st.doc.node(st.selection.objects[0]).unwrap();
        assert!(matches!(&placed.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Star"));
        assert!((placed.geometric_bounds().unwrap().center() - at).hypot() < 1e-6, "placed where it landed");
    };
    let n = undo_len(&app);
    drop_at(&mut app, library(SymbolLibraries::KIND, "basic-shapes", "Star"), on_b, Move).unwrap();
    assert_eq!(undo_len(&app), n + 1, "a library symbol is added and placed in one step");
    symbol_at(&app, on_b);
    drop_at(&mut app, Payload::Symbol(SymbolKey { doc: uid, reverts: 0, name: "Star".into() }), empty, Move).unwrap();
    symbol_at(&app, empty);
}

/// With Object Selection by Path Only, a point inside a filled rectangle and away from its outline is still on art:
/// a brush with art places nothing there.
#[test]
fn a_brush_with_art_dropped_inside_a_fill_with_path_only_places_nothing() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("shape.rectangle", json!({"x": 250, "y": 200, "width": 100, "height": 80})).unwrap();
    app.run("paint.setFill", json!({"color": "#ffffff"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("prefs.set", json!({"key": "objectSelectionByPathOnly", "value": true})).unwrap();
    let uid = app.session.active().unwrap().uid;
    let n = undo_len(&app);
    drop_at(
        &mut app,
        Payload::Brush(BrushKey { doc: uid, reverts: 0, name: "Arrow".into(), group: false }),
        Point::new(300.0, 240.0),
        DropOperation::Move,
    )
    .unwrap();
    assert_eq!(undo_len(&app), n, "{}", app.ui.status);
}

/// A pattern swatch of the Swatches panel dropped where there is no art places a copy of its tile art and tile there,
/// centered on the drop point and selected, in one undo step; a swatch the document does not have, a pattern from
/// elsewhere and a drop inside a fill with Object Selection by Path Only place nothing, and a drop on art fills it.
/// A swatch the document has stamps a rectangle instead (see below).
#[test]
fn a_pattern_swatch_dropped_off_the_art_places_a_copy_of_its_tile_art_there() {
    use crate::panel_drag::SwatchRows;
    let (mut app, _ctx) = app_with_canvas();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let tile = app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Checks", "edit": false})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let document = app.session.active().unwrap().uid;
    let swatch = |name: &str, paint: Paint| {
        let rows = SwatchRows {
            document,
            reverts: 0,
            grabbed: name.into(),
            names: vec![name.into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        };
        Payload::Panel(PanelDrag::Paint { paint, params: json!({"swatch": name}), rows: Some(rows), library: None, source: None })
    };
    let pattern = swatch("Checks", vectorcraft_doc::pattern::pattern_paint("Checks"));
    let off = Point::new(250.0, 220.0);
    let n = undo_len(&app);
    drop_at(&mut app, swatch("Ghost", Paint::solid(Color::from_hex("#ed1c24").unwrap())), off, DropOperation::Move).unwrap();
    let elsewhere = Payload::Panel(PanelDrag::paint(vectorcraft_doc::pattern::pattern_paint("Checks")));
    drop_at(&mut app, elsewhere, off, DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n, "a swatch the document does not have and a pattern from elsewhere place nothing");
    drop_at(&mut app, pattern.clone(), off, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Place Pattern Art");
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let b = st.doc.node(*placed).unwrap().geometric_bounds().unwrap();
    assert!((b.center() - off).hypot() < 0.1, "{b:?}");
    let inside = Point::new(100.0, 100.0);
    app.run("paint.setFill", json!({"ids": [id], "color": "#ffffff"})).unwrap();
    app.run("prefs.set", json!({"key": "objectSelectionByPathOnly", "value": true})).unwrap();
    let n = undo_len(&app);
    drop_at(&mut app, pattern.clone(), inside, DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n, "inside a fill with Object Selection by Path Only is still on art");
    app.run("prefs.set", json!({"key": "objectSelectionByPathOnly", "value": false})).unwrap();
    drop_at(&mut app, pattern, inside, DropOperation::Move).unwrap();
    let fill = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().appearance.fill_paint();
    assert!(matches!(&fill, Paint::Pattern { pattern, .. } if pattern == "Checks"), "{fill:?}");
}

/// A swatch row dropped where there is no art stamps a 20x10mm rectangle of it:
/// one undo step, the rectangle selected and centred on the drop point, filled
/// with the swatch's color and no stroke. A plain swatch applies flat, as on
/// art; only global and spot swatches stay linked (see the strip test).
#[test]
fn a_color_swatch_dropped_off_the_art_places_a_flat_rectangle_there() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let at = Point::new(250.0, 220.0);
    let payload = swatch_drop(&app, vec!["Brick"]);
    let n = undo_len(&app);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Place Swatch Art");
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let node = st.doc.node(*placed).unwrap();
    let b = node.geometric_bounds().unwrap();
    let (w, h) = (20.0 * 72.0 / 25.4, 10.0 * 72.0 / 25.4);
    assert!((b.width() - w).abs() < 1e-6 && (b.height() - h).abs() < 1e-6, "{b:?}");
    assert!((b.center() - at).hypot() < 1e-6, "{b:?} centred on {at:?}");
    let fill = node.appearance.fill_paint();
    assert!(matches!(&fill, Paint::Solid { swatch: None, color, .. } if *color == Color::from_hex("#ed1c24").unwrap()), "{fill:?}");
    assert!(matches!(node.appearance.stroke_paint(), Paint::None), "stamped with no stroke");
}

/// A gradient swatch dropped where there is no art stamps its rectangle with the gradient fitted to it.
#[test]
fn a_gradient_swatch_dropped_off_the_art_places_a_fitted_gradient_rectangle_there() {
    let (mut app, _ctx) = app_with_canvas();
    app.run(
        "swatch.new",
        json!({"name": "Fade", "gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}, "keepModel": true}),
    )
    .unwrap();
    app.run("select.none", json!({})).unwrap();
    let at = Point::new(250.0, 220.0);
    let payload = swatch_drop(&app, vec!["Fade"]);
    let n = undo_len(&app);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1);
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let node = st.doc.node(*placed).unwrap();
    let b = node.geometric_bounds().unwrap();
    assert!((b.center() - at).hypot() < 1e-6, "{b:?} centred on {at:?}");
    let Paint::Gradient(fill) = node.appearance.fill_paint() else { panic!("a gradient fill") };
    assert!(fill.geom.is_none(), "the gradient fits the stamped rectangle");
}

/// Several dragged swatches stamp a row of 20x10mm rectangles, edge to edge in
/// drop order and centred on the drop point; rows that name no paint are
/// skipped. One undo step selects them all. Plain swatches stamp flat; the
/// global one stays linked.
#[test]
fn several_swatches_dropped_off_the_art_place_a_strip_of_rectangles_there() {
    let (mut app, _ctx) = app_with_canvas();
    for (name, color) in ["Brick", "Leaf"].iter().zip(["#ed1c24", "#00a651"]) {
        app.run("swatch.new", json!({"name": name, "color": color})).unwrap();
    }
    app.run("swatch.new", json!({"name": "Lagoon", "color": "#0057ff", "global": true})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let at = Point::new(200.0, 200.0);
    let payload = swatch_drop(&app, vec!["Brick", "Leaf", "Lagoon", "Ghost"]);
    let n = undo_len(&app);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1, "the strip is one undo step");
    assert_eq!(st.selection.objects.len(), 3, "the ghost row places nothing");
    let w = 20.0 * 72.0 / 25.4;
    for (i, (name, color)) in ["Brick", "Leaf", "Lagoon"].into_iter().zip(["#ed1c24", "#00a651", "#0057ff"]).enumerate() {
        let id = st.selection.objects[i];
        let b = st.doc.node(id).unwrap().geometric_bounds().unwrap();
        assert!((b.width() - w).abs() < 1e-6, "{b:?}");
        assert!((b.center() - Point::new(at.x - w + i as f64 * w, at.y)).hypot() < 1e-6, "{b:?}");
        let fill = st.doc.node(id).unwrap().appearance.fill_paint();
        if name == "Lagoon" {
            assert!(matches!(&fill, Paint::Solid { swatch: Some(s), .. } if s == name), "the global swatch stays linked: {fill:?}");
        } else {
            let Paint::Solid { swatch: None, color: c, .. } = fill else { panic!("a flat fill: {fill:?}") };
            assert_eq!(c, Color::from_hex(color).unwrap(), "a plain swatch stamps its color: {fill:?}");
        }
    }
}

/// A swatch dragged from another document stamps its shown color without the link.
#[test]
fn a_foreign_swatch_dropped_off_the_art_places_an_unlinked_rectangle_there() {
    let (mut app, ctx) = app_with_canvas();
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    let (document, reverts) = {
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let payload = Payload::Panel(PanelDrag::Paint {
        paint: Paint::solid(Color::from_hex("#ff0000").unwrap()),
        params: json!({"swatch": "Ink"}),
        rows: Some(SwatchRows {
            document,
            reverts,
            grabbed: "Ink".into(),
            names: vec!["Ink".into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        library: None,
        source: None,
    });
    let at = Point::new(250.0, 180.0);
    let n = undo_len(&app);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1);
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let fill = st.doc.node(*placed).unwrap().appearance.fill_paint();
    let Paint::Solid { swatch, color, .. } = &fill else { panic!("a solid fill: {fill:?}") };
    assert!(swatch.is_none(), "the link stays in the other document: {fill:?}");
    assert_eq!(*color, Color::from_hex("#ff0000").unwrap());
}

/// A foreign swatch from a document whose revert count changed places nothing.
#[test]
fn a_reverted_foreign_swatch_dropped_off_the_art_places_nothing() {
    let (mut app, ctx) = app_with_canvas();
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    let (document, reverts) = {
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let payload = Payload::Panel(PanelDrag::Paint {
        paint: Paint::solid(Color::from_hex("#ff0000").unwrap()),
        params: json!({"swatch": "Ink"}),
        rows: Some(SwatchRows {
            document,
            reverts: reverts + 1,
            grabbed: "Ink".into(),
            names: vec!["Ink".into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        library: None,
        source: None,
    });
    let n = undo_len(&app);
    drop_at(&mut app, payload, Point::new(250.0, 180.0), DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n, "a stale foreign revert count places nothing");
}

/// A foreign Lab spot swatch with `spot_use_lab` off stamps its shown CMYK color, not stored Lab.
#[test]
fn a_foreign_lab_spot_swatch_with_cmyk_display_places_cmyk() {
    let (mut app, ctx) = app_with_canvas();
    let lab = Color::Lab { l: 55.0, a: 60.0, b: 35.0 };
    app.run("swatch.new", json!({"name": "SpotLab", "color": {"l": 55.0, "a": 60.0, "b": 35.0}, "spot": true})).unwrap();
    let expected = {
        let st = app.session.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).spot_use_lab = false;
        st.doc.linked_color(lab, true)
    };
    assert!(matches!(expected, Color::Cmyk { .. }), "{expected:?}");
    let (document, reverts) = {
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let payload = Payload::Panel(PanelDrag::Paint {
        paint: Paint::solid(lab),
        params: json!({"swatch": "SpotLab"}),
        rows: Some(SwatchRows {
            document,
            reverts,
            grabbed: "SpotLab".into(),
            names: vec!["SpotLab".into()],
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        library: None,
        source: None,
    });
    drop_at(&mut app, payload, Point::new(250.0, 180.0), DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let fill = st.doc.node(*placed).unwrap().appearance.fill_paint();
    let Paint::Solid { swatch: None, color: actual, .. } = fill else { panic!("expected unlinked solid fill: {fill:?}") };
    let (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: ec, m: em, y: ey, k: ek }) = (actual, expected) else {
        panic!("expected CMYK shown color: {actual:?} vs {expected:?}");
    };
    assert!((c - ec).abs() < 1e-4 && (m - em).abs() < 1e-4 && (y - ey).abs() < 1e-4 && (k - ek).abs() < 1e-4, "{actual:?} vs {expected:?}");
}

/// Swatch stamps keep their exact 20x10mm size and centre when Align New Objects to Pixel Grid is on.
#[test]
fn a_color_swatch_dropped_off_the_art_ignores_pixel_grid_alignment() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("document.setup", json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let at = Point::new(250.3, 220.7);
    let payload = swatch_drop(&app, vec!["Brick"]);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let b = st.doc.node(*placed).unwrap().geometric_bounds().unwrap();
    let (w, h) = (20.0 * 72.0 / 25.4, 10.0 * 72.0 / 25.4);
    assert!((b.width() - w).abs() < 1e-6 && (b.height() - h).abs() < 1e-6, "{b:?}");
    assert!((b.center() - at).hypot() < 1e-6, "{b:?} centred on {at:?}");
}

/// Stamping swatches inside an already-open `edit.undoGroup.begin` joins that group without closing it early.
#[test]
fn swatch_drop_inside_an_open_undo_group_keeps_it_open() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let n = undo_len(&app);
    app.run("edit.undoGroup.begin", json!({"label": "Outer"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20, "select": false})).unwrap();
    let payload = swatch_drop(&app, vec!["Brick"]);
    drop_at(&mut app, payload, Point::new(250.0, 220.0), DropOperation::Move).unwrap();
    assert!(app.session.active().unwrap().undo_group.is_some(), "outer undo group must stay open");
    app.run("shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20, "select": false})).unwrap();
    app.run("edit.undoGroup.end", json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n + 1, "all edits share the outer undo step");
    assert_eq!(st.history.undo.last().unwrap().label, "Outer");
}

/// With New Art Has Basic Appearance off, stamping a swatch clears inherited extra fills, strokes,
/// effects, opacity, isolate, knockout, and knockout-shape flags.
#[test]
fn swatch_drop_clears_inherited_extra_strokes() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("prefs.set", json!({"key": "newArtBasic", "value": false})).unwrap();
    let multi = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("appearance.addFill", json!({"ids": [multi]})).unwrap();
    app.run("paint.setStroke", json!({"ids": [multi], "color": "#0000ff"})).unwrap();
    app.run("appearance.addStroke", json!({"ids": [multi]})).unwrap();
    app.run("paint.setStroke", json!({"ids": [multi], "color": "#00ff00"})).unwrap();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow", "ids": [multi]})).unwrap();
    app.run("transparency.set", json!({"ids": [multi], "opacity": 50, "isolate": true, "knockout": true, "knockoutShape": true})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Fancy", "id": multi})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    let payload = swatch_drop(&app, vec!["Brick"]);
    drop_at(&mut app, payload, Point::new(250.0, 220.0), DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    let [placed] = st.selection.objects.as_slice() else { panic!("one object selected: {:?}", st.selection.objects) };
    let node = st.doc.node(*placed).unwrap();
    let fills = node.appearance.items.iter().filter(|it| it.is_fill()).count();
    let painted_strokes =
        node.appearance.items.iter().filter(|it| matches!(it, vectorcraft_doc::appearance::AppearanceItem::Stroke(s) if !s.paint.is_none())).count();
    assert_eq!(fills, 1, "one plain fill: {:?}", node.appearance.items);
    assert_eq!(painted_strokes, 0, "no painted strokes: {:?}", node.appearance.items);
    assert!(node.appearance.effects.is_empty(), "effects cleared: {:?}", node.appearance.effects);
    assert!((node.opacity - 1.0).abs() < 1e-6, "opacity reset: {}", node.opacity);
    assert!(!node.isolate, "isolate reset");
    assert_eq!(node.knockout, Default::default(), "knockout reset: {:?}", node.knockout);
    assert!(!node.knockout_shape, "knockoutShape reset");
    assert!(matches!(node.appearance.fill_paint(), Paint::Solid { swatch: None, color, .. } if color == Color::from_hex("#ed1c24").unwrap()));
}

/// When a multi-swatch drop fails partway (e.g. second stamp past canvas limit), art, selection, and paint defaults stay unchanged.
#[test]
fn failed_multi_swatch_drop_preserves_paint_defaults() {
    let (mut app, _ctx) = app_with_canvas();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    app.run("swatch.new", json!({"name": "Leaf", "color": "#00a651"})).unwrap();
    app.run("paint.setFill", json!({"color": "#112233", "defaultsOnly": true})).unwrap();
    app.run("paint.setStroke", json!({"color": "#445566", "defaultsOnly": true})).unwrap();
    let before = app.session.paint.clone();
    let n = undo_len(&app);
    let (nodes_before, selection_before) = {
        let st = app.session.active().unwrap();
        (st.doc.node_count(), st.selection.objects.clone())
    };
    // Standard canvas limit is 4,000,000 pt; place the pair so the 1st stamp fits and the 2nd exceeds it.
    let payload = swatch_drop(&app, vec!["Brick", "Leaf"]);
    assert!(drop_at(&mut app, payload, Point::new(3_999_990.0, 0.0), DropOperation::Move).is_err());
    let st = app.session.active().unwrap();
    assert_eq!(undo_len(&app), n, "failed drop records no undo step");
    assert_eq!(st.doc.node_count(), nodes_before, "failed drop leaves no stamped rectangle");
    assert_eq!(st.selection.objects, selection_before, "failed drop preserves selection");
    assert_eq!(app.session.paint.fill, before.fill, "default fill unchanged");
    assert_eq!(app.session.paint.stroke, before.stroke, "default stroke unchanged");
}

/// A pattern row in a multi-drop fills its rectangle with the pattern instead of placing tile art
/// (a plain swatch stamps flat, as on art), whichever row was grabbed first.
#[test]
fn a_pattern_row_in_a_multi_drop_fills_its_rectangle_there() {
    let (mut app, _ctx) = app_with_canvas();
    let tile = app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Checks", "edit": false})).unwrap();
    app.run("swatch.new", json!({"name": "Brick", "color": "#ed1c24"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let at = Point::new(200.0, 200.0);
    let payload = swatch_drop(&app, vec!["Brick", "Checks"]);
    drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 2);
    let fills: Vec<_> = st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().appearance.fill_paint()).collect();
    assert!(matches!(&fills[0], Paint::Solid { swatch: None, .. }), "a plain swatch stamps flat: {fills:?}");
    assert!(matches!(&fills[1], Paint::Pattern { pattern, .. } if pattern == "Checks"), "{fills:?}");
    // Reverse order: pattern swatch grabbed first still stamps both rows.
    let reverse = swatch_drop(&app, vec!["Checks", "Brick"]);
    drop_at(&mut app, reverse, Point::new(200.0, 260.0), DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 2, "grabbing the pattern first still stamps both rows");
    let fills: Vec<_> = st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().appearance.fill_paint()).collect();
    assert!(matches!(&fills[0], Paint::Pattern { pattern, .. } if pattern == "Checks"), "{fills:?}");
    assert!(matches!(&fills[1], Paint::Solid { swatch: None, .. }), "a plain swatch stamps flat: {fills:?}");
}

/// A swatch drag of the rows `names` in the active document: the grabbed row's
/// paint with its link, as the Swatches panel starts it.
fn swatch_drop(app: &VectorcraftApp, names: Vec<&str>) -> Payload {
    let st = app.session.active().unwrap();
    let paint = st.doc.swatch(names[0]).map(|w| w.paint.clone()).unwrap_or(Paint::None);
    Payload::Panel(PanelDrag::Paint {
        paint,
        params: json!({"swatch": names[0]}),
        rows: Some(SwatchRows {
            document: st.uid,
            reverts: st.reverts,
            grabbed: names[0].into(),
            names: names.iter().map(|n| n.to_string()).collect(),
            groups: false,
            unlinked_process_color: false,
            held: Default::default(),
        }),
        library: None,
        source: None,
    })
}

#[test]
fn a_foreign_brush_drop_never_applies_or_places_a_same_named_brush() {
    let (mut app, ctx) = app_with_canvas();
    let make_brush = |app: &mut VectorcraftApp, width| {
        app.run("shape.rectangle", json!({"x": 15, "y": 15, "width": width, "height": 30})).unwrap();
        app.run("brush.new", json!({"name": "Shared Brush", "type": "art"})).unwrap();
    };
    make_brush(&mut app, 30);
    let document = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    make_brush(&mut app, 60);
    app.run("brush.setCurrent", json!({"name": null})).unwrap();
    let path = NodeId(app.run("path.create", json!({"anchors": [{"x": 50, "y": 200}, {"x": 350, "y": 200}]})).unwrap()["id"].as_u64().unwrap());
    frame(&mut app, &ctx, vec![]);

    let brush_of = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(path).unwrap().appearance.stroke().and_then(|s| s.brush.clone());
    let before = brush_of(&app);
    assert!(before.is_none());
    let history = undo_len(&app);
    let payload = Payload::Brush(BrushKey { doc: document, reverts: 0, name: "Shared Brush".into(), group: false });
    drop_at(&mut app, payload.clone(), Point::new(200.0, 200.0), DropOperation::Move).unwrap();
    assert_eq!(brush_of(&app), before, "the foreign drop leaves the path's stroke alone");
    drop_at(&mut app, payload, Point::new(200.0, 260.0), DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), history, "no artwork is placed on empty canvas either");
}

/// A symbol of another document is added here and placed in one undo step, the source is unchanged, and a symbol of
/// a closed document places nothing.
#[test]
fn a_symbol_from_another_document_is_added_and_placed_in_one_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    app.run("symbol.new", json!({"name": "Leaf"})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    let source = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let key = |doc| Payload::Symbol(SymbolKey { doc, reverts: 0, name: "Leaf".into() });
    let at = Point::new(250.0, 180.0);
    let n = undo_len(&app);
    drop_at(&mut app, key(source), at, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), n + 1);
    let placed = st.selection.objects[0];
    assert!(matches!(&st.doc.node(placed).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Leaf"));
    let n = undo_len(&app);
    let _ = drop_at(&mut app, key(u64::MAX), at, DropOperation::Move);
    assert_eq!(undo_len(&app), n, "a closed source places nothing");
}

/// A colour dropped on a selected mesh recolors the point under the pointer, else the patch's four points; the same
/// colour again records no step.
#[test]
fn a_process_swatch_canvas_drop_keeps_its_color_in_another_document() {
    let (mut app, ctx) = app_with_canvas();
    let name = "Shared Swatch";
    let at = Point::new(250.0, 70.0);
    let add_target = |app: &mut VectorcraftApp| {
        NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    let fill = |app: &VectorcraftApp, target| app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint();

    app.run("swatch.new", json!({"name": name, "color": "#ff0000"})).unwrap();
    let source = app.session.active().unwrap();
    let paint = source.doc.swatch(name).unwrap().paint.clone();
    let rows = SwatchRows {
        document: source.uid,
        reverts: source.reverts,
        grabbed: name.into(),
        names: vec![name.into()],
        groups: false,
        unlinked_process_color: true,
        held: Default::default(),
    };
    let payload = PanelDrag::Paint { paint: paint.clone(), params: json!({"swatch": name}), rows: Some(rows), library: None, source: None };

    let local_target = add_target(&mut app);
    app.run("swatch.edit", json!({"name": name, "color": "#ff8800"})).unwrap();
    let edited = app.session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
    drop_at(&mut app, Payload::Panel(payload.clone()), at, DropOperation::Move).unwrap();
    assert_eq!(fill(&app, local_target), edited, "a same-document drop still resolves the swatch by name");
    assert_ne!(edited, paint);

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": name, "color": "#0000ff"})).unwrap();
    let destination = app.session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
    let target = add_target(&mut app);
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    frame(&mut app, &ctx, vec![]);

    drop_at(&mut app, Payload::Panel(payload), at, DropOperation::Move).unwrap();
    assert_eq!(fill(&app, target), paint);
    assert_eq!(app.session.active().unwrap().doc.swatch(name).unwrap().paint, destination);
}

/// A gradient with a stop linked to a swatch, or a linked solid, dragged from the Gradient Fill thumbnail or the
/// Fill/Stroke proxy into another document keeps the colors it showed there, and does not take a same-name swatch of
/// that document.
#[test]
fn a_linked_paint_drag_keeps_its_colors_in_another_document() {
    let (mut app, ctx) = app_with_canvas();
    let at = Point::new(250.0, 70.0);
    let add_target = |app: &mut VectorcraftApp| {
        NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    let fill = |app: &VectorcraftApp, target| app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000", "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]);
    add_target(&mut app);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    let Paint::Gradient(g) = crate::panels::current_paints(&app).0 else { panic!("a gradient fill") };
    assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Ink"), "the stop is linked");
    let red = g.gradient.stops[0].color;
    let source = app.session.active().map(|st| (st.uid, st.reverts));
    let gradient = PanelDrag::paint_from(Paint::Gradient(g), source);
    let solid = PanelDrag::paint_from(Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 }, source);

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true})).unwrap();
    let target = add_target(&mut app);
    frame(&mut app, &ctx, vec![]);

    drop_at(&mut app, Payload::Panel(gradient), at, DropOperation::Move).unwrap();
    let Paint::Gradient(dropped) = fill(&app, target) else { panic!("a gradient fill") };
    assert_eq!(dropped.gradient.stops[0].color.to_hex(), red.to_hex(), "the stop keeps the color it showed");
    assert!(dropped.gradient.stops.iter().all(|s| s.swatch.is_none()), "no stop links to this document's Ink");

    drop_at(&mut app, Payload::Panel(solid), at, DropOperation::Move).unwrap();
    assert_eq!(fill(&app, target).color().map(|c| c.to_hex()), Some(red.to_hex()), "the solid keeps its color");
    assert!(matches!(fill(&app, target), Paint::Solid { swatch: None, .. }), "the solid takes no swatch of this document");

    // Registration is in every document, so it stays linked.
    drop_at(&mut app, Payload::Panel(PanelDrag::paint_from(Paint::registration(), source)), at, DropOperation::Move).unwrap();
    assert!(fill(&app, target).is_registration(), "Registration stays linked");
}

/// Makes pattern "Checks" of one square of `color` in the active document.
fn make_checks(app: &mut VectorcraftApp, color: &str) {
    let tile = app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [tile], "color": color})).unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Checks", "edit": false})).unwrap();
}

/// A pattern dragged from the Fill/Stroke proxy, or a pattern swatch dragged from another document's Swatches panel,
/// fills art of a document that has a different pattern of its name with the dragged pattern, added there in the same
/// undo step; off the art, the swatch places the dragged pattern's tile art. In its own document the proxy's pattern
/// fills the art and adds nothing.
#[test]
fn a_dragged_pattern_brings_its_own_art_to_another_document() {
    let (mut app, ctx) = app_with_canvas();
    let (at, off) = (Point::new(250.0, 70.0), Point::new(100.0, 220.0));
    let add_target = |app: &mut VectorcraftApp| {
        NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    // The color of the first tile object of the pattern that `target` is filled with, and that pattern's name.
    let filled = |app: &VectorcraftApp, target| {
        let d = &app.session.active().unwrap().doc;
        let Paint::Pattern { pattern, .. } = d.node(target).unwrap().appearance.fill_paint() else { panic!("a pattern fill") };
        let color = d.pattern(&pattern).unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex();
        (pattern, color)
    };
    let paint = vectorcraft_doc::pattern::pattern_paint("Checks");
    make_checks(&mut app, "#ff0000");
    let (uid, reverts) = app.session.active().map(|st| (st.uid, st.reverts)).unwrap();
    let proxy = Payload::Panel(PanelDrag::paint_from(paint.clone(), Some((uid, reverts))));
    let rows = SwatchRows {
        document: uid,
        reverts,
        grabbed: "Checks".into(),
        names: vec!["Checks".into()],
        groups: false,
        unlinked_process_color: false,
        held: Default::default(),
    };
    let row = |rows| {
        Payload::Panel(PanelDrag::Paint { paint: paint.clone(), params: json!({"swatch": "Checks"}), rows: Some(rows), library: None, source: None })
    };
    let own = add_target(&mut app);
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    drop_at(&mut app, proxy.clone(), at, DropOperation::Move).unwrap();
    assert_eq!(filled(&app, own), ("Checks".to_string(), "#ff0000".to_string()), "a drop in its own document");
    assert_eq!(app.session.active().unwrap().doc.patterns.len(), 1);

    for payload in [proxy, row(rows.clone())] {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        make_checks(&mut app, "#0000ff");
        let target = add_target(&mut app);
        app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
        frame(&mut app, &ctx, vec![]);
        let n = undo_len(&app);
        drop_at(&mut app, payload.clone(), at, DropOperation::Move).unwrap();
        let (name, color) = filled(&app, target);
        assert_eq!(color, "#ff0000", "the dragged pattern, not this document's Checks");
        assert_ne!(name, "Checks");
        assert_eq!(undo_len(&app), n + 1, "added and applied in one step");
        drop_at(&mut app, payload, at, DropOperation::Move).unwrap();
        assert_eq!(app.session.active().unwrap().doc.patterns.len(), 2, "a second drop uses the pattern it added");
        app.run("select.none", json!({})).unwrap();
    }
    // The tile art of the dragged swatch, off the art.
    drop_at(&mut app, row(rows.clone()), off, DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    let NodeKind::Group { children, .. } = &st.doc.node(st.selection.objects[0]).unwrap().kind else { panic!("the placed tile") };
    assert_eq!(children[1].appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
    // Rows, and a proxy's pattern, of contents that File › Revert replaced in the source place and paint nothing.
    let n = undo_len(&app);
    drop_at(&mut app, row(SwatchRows { reverts: reverts + 1, ..rows }), off, DropOperation::Move).unwrap();
    let stale = Payload::Panel(PanelDrag::paint_from(paint.clone(), Some((uid, reverts + 1))));
    drop_at(&mut app, stale, at, DropOperation::Move).unwrap();
    assert_eq!(undo_len(&app), n);
}

/// A pattern whose document was closed before the drop is refused, and the art keeps its fill.
#[test]
fn a_dragged_pattern_of_a_closed_document_changes_nothing() {
    let (mut app, _ctx) = app_with_canvas();
    make_checks(&mut app, "#0000ff");
    app.run("shape.rectangle", json!({"x": 200, "y": 20, "width": 100, "height": 100})).unwrap();
    let before = (undo_len(&app), app.session.active().unwrap().doc.clone());
    let gone = PanelDrag::paint_from(vectorcraft_doc::pattern::pattern_paint("Checks"), Some((u64::MAX, 0)));
    assert!(drop_at(&mut app, Payload::Panel(gone), Point::new(250.0, 70.0), DropOperation::Move).is_err());
    assert_eq!((undo_len(&app), &app.session.active().unwrap().doc), (before.0, &before.1));
}

#[test]
fn a_swatch_drag_keeps_its_color_after_next_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let name = "Shared Swatch";
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("swatch.new", json!({"name": name, "color": "#ff0000"})).unwrap();
    let source = app.session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("swatch.new", json!({"name": name, "color": "#0000ff"})).unwrap();
    let target = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    let destination = app.session.active().unwrap().uid;
    app.run("window.previousDocument", json!({})).unwrap();

    let mut panel = Panel::new(app, |app, ui| {
        app.sync_views();
        ui.allocate_ui_with_layout(egui::vec2(280.0, 480.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            crate::panels::swatches::show(app, ui);
        });
        canvas::show(app, ui);
    });
    let label = "Shared Swatch, #ff0000";
    let from = panel.rect(label).center();
    let to = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    panel.drag_hold_role(label, Role::LIST_ITEM, to - from);
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the Swatches row starts a paint drag");
    panel.key(Key::F6, Modifiers::COMMAND);
    assert_eq!(panel.app().session.active().unwrap().uid, destination);
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the drag stays held during Next Document");
    panel.release();

    let app = panel.app();
    assert_eq!(app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint(), source);
}

#[test]
fn linked_swatch_drops_stay_in_their_source_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    for spot in [false, true] {
        for (different_drawing, same_name) in [(false, false), (true, false), (true, true)] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            let name = "Shared Swatch";
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("swatch.new", json!({"name": name, "color": "#ff0000", "global": true, "spot": spot})).unwrap();
            if different_drawing {
                app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            }
            if same_name {
                app.run("swatch.new", json!({"name": name, "color": "#0000ff", "global": true})).unwrap();
            }
            let target = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
            app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
            let destination = app.session.active().unwrap().uid;
            if different_drawing {
                app.run("window.previousDocument", json!({})).unwrap();
            }
            let mut panel = Panel::new(app, |app, ui| {
                app.sync_views();
                ui.allocate_ui_with_layout(egui::vec2(280.0, 480.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    crate::panels::swatches::show(app, ui);
                });
                canvas::show(app, ui);
            });
            let label = "Shared Swatch, #ff0000";
            let from = panel.rect(label).center();
            let to = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
            panel.drag_hold_role(label, Role::LIST_ITEM, to - from);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the Swatches row starts a paint drag");
            if different_drawing {
                panel.key(Key::F6, Modifiers::COMMAND);
            }
            assert_eq!(panel.app().session.active().unwrap().uid, destination);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the drag stays active");
            panel.release();
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            let fill = doc.node(target).unwrap().appearance.fill_paint();
            if different_drawing {
                assert_eq!(fill, Paint::solid(Color::rgb8(0, 255, 0)), "the destination fill stays unchanged");
                assert_eq!(app.ui.status, "A linked color swatch can only be applied in its own document.");
                assert_eq!(doc.swatch(name).and_then(|s| s.paint.color()), same_name.then_some(Color::rgb8(0, 0, 255)));
            } else {
                assert_eq!(fill, doc.tint_paint(name, 1.0).unwrap(), "the fill remains linked to its swatch");
            }
        }
    }
}

#[test]
fn a_color_dropped_on_a_selected_mesh_recolors_the_point_or_patch_under_it() {
    use vectorcraft_doc::GradientMesh;
    let (mut app, _ctx) = app_with_canvas();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("object.mesh.create", json!({"ids": [id.0], "rows": 2, "columns": 2})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mesh = |app: &VectorcraftApp| -> Option<GradientMesh> {
        match &app.session.active().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Mesh(m) => Some(m.clone()),
            _ => None,
        }
    };
    let m = mesh(&app).unwrap();
    let before: Vec<_> = m.points.iter().map(|q| q.color).collect();
    let drop = |app: &mut VectorcraftApp, c: Color, at: Point| {
        drop_at(app, Payload::Panel(PanelDrag::paint(Paint::solid(c))), at, DropOperation::Move).unwrap();
        mesh(app).unwrap().points.iter().map(|q| q.color).collect::<Vec<_>>()
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let after = drop(&mut app, red, m.points[4].p);
    assert_eq!((0..9).filter(|i| after[*i] != before[*i]).count(), 1, "only the point under the pointer");
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let patch = Point::new((m.points[0].p.x + m.points[4].p.x) / 2.0, (m.points[0].p.y + m.points[4].p.y) / 2.0);
    let after = drop(&mut app, blue, patch);
    assert_eq!([0, 1, 3, 4].map(|i| after[i]), [blue; 4]);
    let n = undo_len(&app);
    drop(&mut app, blue, patch);
    assert_eq!(undo_len(&app), n, "the same color records no step");
    // A spot color stays linked to its swatch.
    app.run("swatch.new", json!({"name": "Gold", "color": "#c8a028", "spot": true})).unwrap();
    let gold = app.session.active().unwrap().doc.tint_paint("Gold", 0.4).unwrap();
    drop_at(&mut app, Payload::Panel(PanelDrag::paint(gold.clone())), m.points[4].p, DropOperation::Move).unwrap();
    assert_eq!(mesh(&app).unwrap().points[4].paint(), gold);
    let foreign = app.session.active().unwrap().uid + 1;
    drop_at(&mut app, Payload::Panel(PanelDrag::paint_from(gold.clone(), Some((foreign, 0)))), m.points[4].p, DropOperation::Move).unwrap();
    assert_eq!(mesh(&app).unwrap().points[4].paint(), Paint::solid(gold.color().unwrap()), "foreign proxy links are removed");
}

/// A selected mesh that its own Transform draws elsewhere takes a dropped color on its grid.
#[test]
fn a_color_dropped_on_the_grid_of_a_mesh_its_own_transform_moves_recolors_it() {
    let (mut app, _ctx) = app_with_canvas();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("object.mesh.create", json!({"ids": [id.0], "rows": 2, "columns": 2})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("effect.apply", json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 300}})).unwrap();
    let center = |app: &VectorcraftApp| {
        let NodeKind::Mesh(m) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("a mesh") };
        m.points[4].clone()
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    assert_ne!(center(&app).color, red);
    let at = center(&app).p;
    drop_at(&mut app, Payload::Panel(PanelDrag::paint(Paint::solid(red))), at, DropOperation::Move).unwrap();
    assert_eq!(center(&app).color, red);
}

/// A selected mesh that is the key of a blend, which draws it a quarter turn from where it is stored,
/// takes a dropped color at the patch drawn under the pointer.
#[test]
fn a_color_dropped_on_a_turned_blend_key_recolors_the_patch_drawn_there() {
    use craft_geom::{PathData, Rect, SubPath, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, BlendOrientation, BlendSpacing, BlendSpec, GradientMesh, Node};
    let (mut app, _ctx) = app_with_canvas();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let (layer, blend, first, key) = (doc.layers[0].id, doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
    let mesh = GradientMesh::from_surface(2, 2, &|u, v| Point::new(40.0 + 120.0 * u, 60.0 + 80.0 * v), &|_, _| Color::WHITE);
    let square = shapes::rectangle(Rect::new(-210.0, -110.0, -190.0, -90.0));
    let children = vec![Arc::new(Node::path(first, square, Appearance::default_art())), Arc::new(Node::new(key, NodeKind::Mesh(mesh)))];
    // The spine comes down to the mesh, so Align to Path turns the mesh about (100, 100).
    let spine = SubPath::polyline(&[Point::new(-200.0, -100.0), Point::new(100.0, -100.0), Point::new(100.0, 100.0)], false);
    let spec = BlendSpec {
        spacing: BlendSpacing::Steps(1),
        orientation: BlendOrientation::AlignToPath,
        spine: Some(PathData::single(spine)),
        key_anchors: vec![0, 2],
        ..Default::default()
    };
    doc.insert(Some(layer), usize::MAX, Node::new(blend, NodeKind::Blend { children, spec: Box::new(spec) })).unwrap();
    // The middle of the first patch is stored at (70, 80), and the second patch at (120, 70).
    let drawn = vectorcraft_doc::hit::drawn_transform(doc, key) * Point::new(70.0, 80.0);
    assert!(drawn.distance(Point::new(120.0, 70.0)) < 1e-6, "a quarter turn: {drawn:?}");
    app.run("select.set", json!({"ids": [key.0]})).unwrap();
    let red = Color::rgb(1.0, 0.0, 0.0);
    drop_at(&mut app, Payload::Panel(PanelDrag::paint(Paint::solid(red))), drawn, DropOperation::Move).unwrap();
    let NodeKind::Mesh(m) = &app.session.active().unwrap().doc.node(key).unwrap().kind else { panic!("a mesh") };
    let recolored: Vec<usize> = (0..m.points.len()).filter(|i| m.points[*i].color == red).collect();
    assert_eq!(recolored, [0, 1, 3, 4]);
}

/// Mesh drops resolve row identity locally and discard proxy links from another document.
#[test]
fn mesh_drops_keep_only_the_destination_documents_links() {
    use vectorcraft_doc::GradientMesh;
    for (global, spot) in [(true, true), (true, false), (false, false)] {
        let (mut app, _ctx) = app_with_canvas();
        app.run("swatch.new", json!({"name": "Ink", "color": "#c8a028", "global": global, "spot": spot})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        app.run("object.mesh.create", json!({"ids": [id.0], "rows": 2, "columns": 2})).unwrap();
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        let mesh = |app: &VectorcraftApp| -> GradientMesh {
            let NodeKind::Mesh(m) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("a mesh") };
            m.clone()
        };
        let at = mesh(&app).points[4].p;
        let st = app.session.active().unwrap();
        let paint = st.doc.swatch("Ink").unwrap().paint.clone();
        let rows = SwatchRows {
            document: st.uid,
            reverts: st.reverts,
            grabbed: "Ink".into(),
            names: vec!["Ink".into()],
            groups: false,
            unlinked_process_color: !global && !spot,
            held: Default::default(),
        };
        let row = PanelDrag::Paint { paint, params: json!({"swatch": "Ink"}), rows: Some(rows.clone()), library: None, source: None };
        drop_at(&mut app, Payload::Panel(row.clone()), at, DropOperation::Move).unwrap();
        assert_eq!(mesh(&app).points[4].swatch.is_some(), global || spot);
        if global || spot {
            app.run("swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50})).unwrap();
            let mut tint_row = row.clone();
            if let PanelDrag::Paint { paint, params, .. } = &mut tint_row {
                *paint = app.session.active().unwrap().doc.swatch("Ink half").unwrap().paint.clone();
                *params = json!({"swatch": "Ink half"});
            }
            drop_at(&mut app, Payload::Panel(tint_row.clone()), at, DropOperation::Move).unwrap();
            assert_eq!(mesh(&app).points[4].paint(), app.session.active().unwrap().doc.tint_paint("Ink", 0.5).unwrap());
            let stored = app.session.active().unwrap().doc.swatch("Ink half").unwrap().paint.color().unwrap();
            app.run("swatch.delete", json!({"name": "Ink", "unlink": false})).unwrap();
            drop_at(&mut app, Payload::Panel(tint_row.clone()), at, DropOperation::Move).unwrap();
            assert_eq!(mesh(&app).points[4].paint(), Paint::solid(stored), "an orphan tint keeps its stored color without a dangling link");
            app.run("swatch.delete", json!({"name": "Ink half"})).unwrap();
            let before = mesh(&app);
            assert!(drop_at(&mut app, Payload::Panel(tint_row), at, DropOperation::Move).is_err());
            assert_eq!(mesh(&app), before, "a deleted tint row changes nothing");
            // Restore the local swatch so the foreign proxy below has a matching destination.
            app.run("swatch.new", json!({"name": "Ink", "color": "#c8a028", "global": global, "spot": spot})).unwrap();
            drop_at(&mut app, Payload::Panel(row.clone()), at, DropOperation::Move).unwrap();
            assert!(mesh(&app).points[4].swatch.is_some());
        }
        let linked = mesh(&app).points[4].paint();
        let source = app.session.active().unwrap().uid;
        // A proxy from another drawing must not attach to a same-name, same-color swatch.
        drop_at(&mut app, Payload::Panel(PanelDrag::paint_from(linked, Some((source + 1, 0)))), at, DropOperation::Move).unwrap();
        assert!(mesh(&app).points[4].swatch.is_none());
        let before = mesh(&app);
        let mut stale = row.clone();
        if let PanelDrag::Paint { rows: Some(r), .. } = &mut stale {
            r.reverts += 1;
        }
        drop_at(&mut app, Payload::Panel(stale), at, DropOperation::Move).unwrap();
        assert_eq!(mesh(&app), before, "stale rows apply nothing");
        let mut missing = row.clone();
        if let PanelDrag::Paint { params, .. } = &mut missing {
            *params = json!({"swatch": "Missing"});
        }
        assert!(drop_at(&mut app, Payload::Panel(missing), at, DropOperation::Move).is_err());
        assert_eq!(mesh(&app), before, "a missing swatch changes nothing");
        if global || spot {
            let mut foreign = row;
            if let PanelDrag::Paint { rows: Some(r), .. } = &mut foreign {
                r.document += 1;
            }
            assert!(drop_at(&mut app, Payload::Panel(foreign), at, DropOperation::Move).is_err());
            assert_eq!(mesh(&app), before, "foreign linked rows are refused");
        }
    }
}

/// Carried artwork dropped back in its own document moves by the offset on the canvas, also inside a
/// key its blend turns: the bar drawn at (240, 220)–(260, 280) lands 20 pt below that.
#[test]
fn carried_art_inside_a_turned_blend_key_moves_by_the_offset_on_the_canvas() {
    let (mut app, _) = app_with_canvas();
    let mut add = |x, y, w, h| app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].clone();
    // The square keeps the center of the key in place.
    let (first, square, bar) = (add(40, 40, 20, 20), add(150, 150, 200, 200), add(220, 240, 60, 20));
    let key = app.run("object.group", json!({"ids": [square, bar]})).unwrap()["id"].clone();
    let blend = app.run("object.blend.make", json!({"ids": [first, key], "steps": 1, "orientation": "path"})).unwrap()["id"].clone();
    app.run("object.blend.spine.addAnchor", json!({"id": blend, "x": 150, "y": 150})).unwrap();
    app.run("object.blend.spine.moveAnchor", json!({"id": blend, "anchor": 1, "x": 250, "y": 50})).unwrap();
    let id = NodeId(bar.as_u64().unwrap());
    let st = app.session.active().unwrap();
    let grab = Point::new(250.0, 270.0);
    let art = CarriedArt { document: st.uid, ids: vec![id], grab, revision: st.revision, before: st.doc.clone() };
    let n = undo_len(&app);
    drop_at(&mut app, Payload::Art(art), Point::new(250.0, 290.0), DropOperation::Move).unwrap();
    let drawn = vectorcraft_doc::hit::drawn_object(&app.session.active().unwrap().doc, id).unwrap().geometric_bounds().unwrap();
    let want = craft_geom::Rect::new(240.0, 240.0, 260.0, 300.0);
    assert!((drawn.origin() - want.origin()).hypot() < 1e-6 && (drawn.size() - want.size()).to_vec2().hypot() < 1e-6, "{drawn:?}");
    assert_eq!(undo_len(&app), n + 1);
}

/// Carried artwork dropped in another document is copied there and the source stays; a source edited since the carry
/// began is not carried (the drop's target refuses it, so `apply_drop` is never reached: its revision no longer matches).
#[test]
fn carried_art_dropped_in_another_document_is_copied_and_the_source_stays() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Source"})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    let st = app.session.active().unwrap();
    let art = CarriedArt { document: st.uid, ids: vec![id], grab: Point::new(100.0, 100.0), revision: st.revision, before: st.doc.clone() };
    let source = st.doc.clone();
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Target"})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let n = undo_len(&app);
    drop_at(&mut app, Payload::Art(art), Point::new(170.0, 120.0), DropOperation::Move).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), n + 1);
    let placed = st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap();
    assert!((placed.center().x - 170.0).abs() < 0.01 && (placed.center().y - 120.0).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[0].doc, source);
}

/// Carried artwork lands in another document stacked as in its own, also with the object in front selected first.
#[test]
fn carried_art_dropped_in_another_document_keeps_its_stacking_order() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Source"})).unwrap();
    let mut add = |x, w| {
        let made = app.run("shape.rectangle", json!({"x": x, "y": 50, "width": w, "height": 100})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    };
    let (back, front) = (add(50, 100), add(100, 60));
    let st = app.session.active().unwrap();
    let art = CarriedArt { document: st.uid, ids: vec![front, back], grab: Point::new(120.0, 100.0), revision: st.revision, before: st.doc.clone() };
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Target"})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    drop_at(&mut app, Payload::Art(art), Point::new(170.0, 120.0), DropOperation::Move).unwrap();
    let placed = app.session.active().unwrap().doc.layers[0].children().unwrap();
    let widths: Vec<f64> = placed.iter().map(|n| n.geometric_bounds().unwrap().width().round()).collect();
    assert_eq!(widths, [100.0, 60.0], "the narrow rectangle stays in front");
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

#[test]
fn a_canvas_art_drag_cannot_make_a_graphic_style_after_file_revert() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::runtime::drag;

    struct SavedFile(std::path::PathBuf);
    impl Drop for SavedFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn canvas_and_styles(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        egui::Panel::top("audit-styles").exact_size(220.0).show(ui, |ui| crate::panels::graphic_styles::show(app, ui));
        canvas::show(app, ui);
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
    let path = SavedFile(std::env::temp_dir().join(format!("vc-ui-artwork-drop-revert-{}.vectorcraft", std::process::id())));
    app.run("file.saveAs", json!({"path": path.0})).unwrap();
    assert!(path.0.is_file());
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [id.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    let mut panel = Panel::new(app, canvas_and_styles);
    let carry_to_style = |panel: &mut Panel| {
        let at = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        let target = panel.rect("Drop Target").center();
        panel.frame_with(vec![Event::PointerMoved(at), button(at, true)]);
        panel.frame_with(vec![Event::PointerMoved(at + egui::vec2(20.0, 0.0))]);
        assert!(panel.app().session.active().unwrap().interaction.is_some(), "the Selection tool starts a move");
        panel.frame_with(vec![Event::PointerMoved(target)]);
        panel.frame();
        let carried = drag::active::<PanelDrag>(panel.ctx());
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { ids, .. }) if ids == &[id]), "the canvas starts the panel payload");
        assert!(drag::mark(panel.ctx()).is_some(), "Graphic Styles accepts artwork dragged from the current contents");
    };
    carry_to_style(&mut panel);

    let (uid, reverts) = {
        let app = panel.app();
        let state = app.session.active().unwrap();
        (state.uid, state.reverts)
    };
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    let styles = |app: &VectorcraftApp| app.session.active().unwrap().doc.graphic_styles.len();
    let count = {
        let app = panel.app();
        let state = app.session.active().unwrap();
        assert_eq!((state.uid, state.reverts), (uid, reverts + 1));
        assert!(state.doc.node(id).is_some(), "the restored object keeps the same ID");
        styles(&app)
    };
    panel.frame();
    assert!(drag::mark(panel.ctx()).is_none());
    panel.release();
    assert_eq!(styles(&panel.app()), count, "a drag from discarded art cannot create a style from restored art");
    carry_to_style(&mut panel);
    panel.release();
    assert_eq!(styles(&panel.app()), count + 1, "a fresh drag can still create a style from the restored artwork");
}

/// A Selection, Direct Selection or Group Selection move that leaves the canvas hands the art to the drag session
/// with the ids the move started with, and the move waits where it was last.
#[test]
fn art_moved_off_the_canvas_is_carried_by_every_selection_tool() {
    for tool in ["selection", "directSelection", "groupSelection"] {
        let (mut app, ctx) = app_with_canvas();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let start = view.to_screen(Point::new(100.0, 100.0));
        frame(&mut app, &ctx, vec![Event::PointerMoved(start), button(start, true)]);
        frame(&mut app, &ctx, vec![Event::PointerMoved(start + egui::vec2(40.0, 0.0))]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move is live");
        // The tab strip is off the canvas.
        frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(500.0, 2.0))]);
        frame(&mut app, &ctx, vec![]);
        let carried = craft::ui::runtime::drag::active::<PanelDrag>(&ctx);
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { ids, .. }) if ids == &[id]), "{tool}");
    }
}

/// When a pass moves the selection on the canvas and then off it, the carry records the revision the source has
/// once the move on the canvas is applied. Panes compare against that revision.
#[test]
fn art_carried_in_the_pass_of_a_move_on_the_canvas_keeps_the_source_revision() {
    let (mut app, ctx) = app_with_canvas();
    let a = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 200, "y": 50, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.select_tool("selection");
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let start = view.to_screen(Point::new(100.0, 100.0));
    frame(&mut app, &ctx, vec![Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(start + egui::vec2(40.0, 0.0))]);
    assert!(app.session.tool_moves_selection(), "the move is live");
    let before = app.session.active().unwrap().revision;
    frame(&mut app, &ctx, vec![Event::PointerMoved(start + egui::vec2(60.0, 10.0)), Event::PointerMoved(Pos2::new(500.0, 2.0))]);
    frame(&mut app, &ctx, vec![]);
    let st = app.session.active().unwrap();
    assert!(st.revision > before, "the move on the canvas is applied");
    let carried = craft::ui::runtime::drag::active::<CarriedArt>(&ctx).expect("the art is carried");
    assert_eq!((carried.document, carried.revision), (st.uid, st.revision), "the carry has the source's revision");
}

/// A move of anchors stays a reshape: no art is handed to the panels.
#[test]
fn an_anchor_dragged_off_the_canvas_is_not_carried() {
    let (mut app, ctx) = app_with_canvas();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]]})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let corner = app.canvas_view().unwrap().to_screen(Point::new(50.0, 50.0));
    frame(&mut app, &ctx, vec![Event::PointerMoved(corner), button(corner, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(corner + egui::vec2(20.0, 0.0))]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(500.0, 2.0))]);
    frame(&mut app, &ctx, vec![]);
    assert!(craft::ui::runtime::drag::active::<PanelDrag>(&ctx).is_none());
}

#[test]
fn a_foreign_appearance_drop_never_copies_a_matching_local_object() {
    let (mut app, ctx) = app_with_canvas();
    let add = |app: &mut VectorcraftApp, x| {
        NodeId(app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    let source = add(&mut app, 20);
    let (document, reverts) = (app.session.active().unwrap().uid, app.session.active().unwrap().reverts);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let other = add(&mut app, 20);
    assert_eq!(source, other, "both documents have different objects with the same local ID");
    app.run("paint.setFill", json!({"color": "#ed1c24"})).unwrap();
    let target = add(&mut app, 200);
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    frame(&mut app, &ctx, vec![]);

    let fill = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    let before = fill(&app);
    let history = undo_len(&app);
    let foreign = PanelDrag::Appearance { document, reverts, source };
    drop_at(&mut app, Payload::Panel(foreign), Point::new(250.0, 70.0), DropOperation::Move).unwrap();
    assert_eq!(fill(&app), before);
    assert_eq!(undo_len(&app), history, "a foreign appearance drop makes no edit");
}

/// An appearance held across File › Revert, released on the canvas: the restored object with the same ID keeps its
/// look, both where the canvas takes the drop and where the drop is applied. A drag started after the revert copies.
#[test]
fn an_appearance_drop_after_file_revert_leaves_the_restored_object_unchanged() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::contract::{ListDrag, Role};
    use craft::ui::list::{List, ListRow};
    use craft::ui::runtime::drag;

    fn source_and_canvas(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.sync_views();
        let st = app.session.active().unwrap();
        let (document, reverts) = (st.uid, st.reverts);
        let source = st.doc.layers[0].children().unwrap()[0].id;
        egui::Panel::top("appearance-source").exact_size(60.0).show(ui, |ui| {
            let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
            List::<usize>::new("Appearance source")
                .drag_payload(move |_: &ListDrag<usize>| Some(PanelDrag::Appearance { document, reverts, source }))
                .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged appearance"));
        });
        canvas::show(app, ui);
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let add = |app: &mut VectorcraftApp, x, color| {
        let id = NodeId(app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        app.run("paint.setFill", json!({"color": color, "ids": [id.0]})).unwrap();
        id
    };
    let source = add(&mut app, 20, "#ff0000");
    let target = add(&mut app, 260, "#0000ff");
    let folder = vectorcraft_testkit::TempDir::new("canvas-appearance-drop-revert");
    let path = folder.join("drawing.vectorcraft");
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("shape.ellipse", json!({"x": 20, "y": 20, "width": 20, "height": 20})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let fill = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint();
    let (red, blue) = (app.session.active().unwrap().doc.node(source).unwrap().appearance.fill_paint(), fill(&app));
    assert_ne!(red, blue);

    let mut panel = Panel::new(app, source_and_canvas);
    let hold = |panel: &mut Panel| {
        let from = panel.rect("Dragged appearance").center();
        let to = panel.app().canvas_view().unwrap().to_screen(Point::new(310.0, 150.0));
        panel.drag_hold_role("Dragged appearance", Role::LIST_ITEM, to - from);
        let carried = drag::active::<PanelDrag>(panel.ctx());
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { source: s, .. }) if *s == source), "the source drags its appearance");
    };
    hold(&mut panel);
    assert!(drag::mark(panel.ctx()).is_some(), "the canvas takes an appearance from the current contents");
    let opening = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.frame();
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), (opening.0, opening.1 + 1));
        assert!(st.doc.node(source).is_some() && st.doc.node(target).is_some(), "the restored objects keep their IDs");
        st.history.undo.len()
    };
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the revert leaves the drag held");
    assert!(drag::mark(panel.ctx()).is_none(), "the canvas refuses an appearance carried from before the revert");
    panel.release();
    assert_eq!(fill(&panel.app()), blue, "the restored object with the same ID keeps its look");
    assert_eq!(undo_len(&panel.app()), history, "the stale drop makes no edit");

    let stale = PanelDrag::Appearance { document: opening.0, reverts: opening.1, source };
    let at = Point::new(310.0, 150.0);
    drop_at(&mut panel.app(), Payload::Panel(stale), at, DropOperation::Move).unwrap();
    assert_eq!(fill(&panel.app()), blue, "a stale appearance that reaches the drop is not applied");

    hold(&mut panel);
    panel.release();
    assert_eq!(fill(&panel.app()), red, "a drag started after the revert copies the appearance");
}

/// A graphic style, brush or symbol held across File › Revert, released on art on the canvas, makes no edit to the
/// restored contents, both where the canvas takes the drop and where the drop is applied. The same drag started after
/// the revert still applies or places it.
#[test]
fn a_style_brush_or_symbol_held_across_file_revert_is_not_dropped_on_the_canvas() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::runtime::drag;

    fn beside_canvas(app: &mut VectorcraftApp, ui: &mut egui::Ui, panel: fn(&mut VectorcraftApp, &mut egui::Ui)) {
        app.sync_views();
        egui::Panel::top("source panel").exact_size(220.0).show(ui, |ui| panel(app, ui));
        canvas::show(app, ui);
    }
    fn styles(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        beside_canvas(app, ui, crate::panels::graphic_styles::show);
    }
    fn brushes(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        beside_canvas(app, ui, crate::panels::brushes::show);
    }
    fn symbols(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        beside_canvas(app, ui, crate::panels::symbols::show);
    }

    type Show = fn(&mut VectorcraftApp, &mut egui::Ui);
    let panels: [(&str, Show); 3] = [("style", styles), ("brush", brushes), ("symbol", symbols)];
    for (kind, show) in panels {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 30})).unwrap();
        app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
        match kind {
            "style" => app.run("graphicStyle.new", json!({"name": "Held"})).map(drop),
            "brush" => app
                .run("brush.new", json!({"name": "Held", "type": "art"}))
                .and_then(|_| app.run("brush.setCurrent", json!({"name": null})).map(drop)),
            _ => app.run("symbol.new", json!({"name": "Held"})).map(drop),
        }
        .unwrap();
        app.run("path.create", json!({"anchors": [{"x": 200, "y": 150}, {"x": 380, "y": 150}]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("canvas-panel-item-drop-revert");
        let path = folder.join("drawing.vectorcraft");
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("shape.ellipse", json!({"x": 20, "y": 250, "width": 20, "height": 20})).unwrap();
        app.run("select.none", json!({})).unwrap();

        let mut panel = Panel::new(app, show);
        let hold = |panel: &mut Panel| {
            let from = panel.rect("Held").center();
            let to = panel.app().canvas_view().unwrap().to_screen(Point::new(290.0, 150.0));
            panel.drag_hold_between(from, to);
        };
        hold(&mut panel);
        assert!(drag::mark(panel.ctx()).is_some(), "{kind}: the canvas takes it from the current contents");
        let opening = panel.app().session.active().map(|st| (st.uid, st.reverts)).unwrap();
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().map(|st| (st.uid, st.reverts)), Some((opening.0, opening.1 + 1)));
        let history = undo_len(&panel.app());
        assert!(drag::mark(panel.ctx()).is_none(), "{kind}: the canvas refuses it once the contents it came from are gone");
        panel.release();
        assert_eq!(undo_len(&panel.app()), history, "{kind}: the stale drop makes no edit");

        let stale = match kind {
            "style" => Payload::Style(StyleDrag { document: opening.0, reverts: opening.1, name: "Held".into() }),
            "brush" => Payload::Brush(BrushKey { doc: opening.0, reverts: opening.1, name: "Held".into(), group: false }),
            _ => Payload::Symbol(SymbolKey { doc: opening.0, reverts: opening.1, name: "Held".into() }),
        };
        drop_at(&mut panel.app(), stale, Point::new(290.0, 150.0), DropOperation::Move).unwrap();
        assert_eq!(undo_len(&panel.app()), history, "{kind}: a stale payload that reaches the drop is not applied");

        hold(&mut panel);
        panel.release();
        assert_eq!(undo_len(&panel.app()), history + 1, "{kind}: a drag started after the revert is still dropped");
    }
}
