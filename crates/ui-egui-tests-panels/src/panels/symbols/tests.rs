use craft::ui::dialog::DialogId;
use egui::{Key, Modifiers, vec2};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use crate::dialogs::symbol_options;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/symbols/tests.rs");

/// The whole Control bar.
fn whole_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    crate::chrome::control_bar(app, ui);
}

use crate::testing::windowed;

/// Symbol Options' fields reach `symbol.new` and `symbol.options`: a new symbol opens with a free
/// name, Movie Clip, Dynamic and Align to Pixel Grid off, and OK makes it in the art's place; the
/// edit flow renames, keeps Export Type and sets Symbol Type; Align to Pixel Grid and the 9-slice
/// guides go both ways, a guide kept exactly while its field is untouched; an empty or taken name
/// keeps the dialog open. The New Symbol button opens what F8's command opens, and with nothing
/// selected neither opens a dialog.
#[test]
fn dialog_fields_to_symbol_params() {
    type Fill = fn(&mut VectorcraftApp, &str);
    let rows: [(&str, Setup, Fill); 7] = [
        ("a new symbol's defaults", one_rect, |app, what| {
            app.run("ui.symbolOptions", json!({})).unwrap();
            assert_eq!(dialog_kind(app).as_deref(), Some(symbol_options::KIND), "{what}");
            assert!(symbols(app).is_empty(), "{what}: no symbol before OK");
            let fields = ["name", "exportType", "type", "alignToPixelGrid", "nineSlice"].map(|key| field(app, key));
            assert_eq!(fields, [json!("New Symbol"), json!("movieClip"), json!("dynamic"), json!(false), json!(false)], "{what}");
            ok(app);
            assert_eq!(dialog_kind(app), None, "{what}: OK closes it");
            let list = app.run("symbol.list", json!({})).unwrap();
            assert_eq!((&list["symbols"][0]["exportType"], &list["symbols"][0]["type"]), (&json!("movieClip"), &json!("dynamic")), "{what}");
            assert_eq!(art(app, "New Symbol"), (1, 0), "{what}: an instance takes the rectangle's place");
        }),
        (
            "the edit flow",
            || {
                let mut app = one_rect();
                app.run("symbol.new", json!({})).unwrap();
                app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 30, "height": 20})).unwrap();
                app
            },
            |app, what| {
                // The next one is offered a name no symbol has, and OK keeps the name typed and Export Type.
                app.run("ui.symbolOptions", json!({})).unwrap();
                assert_eq!(field(app, "name"), json!("New Symbol 2"), "{what}");
                set_field(app, "name", json!("Badge"));
                set_field(app, "exportType", json!("graphic"));
                ok(app);
                assert_eq!(symbols(app), ["New Symbol", "Badge"], "{what}");
                assert_eq!(app.run("symbol.list", json!({})).unwrap()["symbols"][1]["exportType"], "graphic", "{what}");
                // Symbol Options on a symbol renames it, keeps Export Type and sets Symbol Type.
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Badge"})).unwrap();
                assert_eq!(field(app, "exportType"), json!("graphic"), "{what}");
                set_field(app, "name", json!("Mark"));
                set_field(app, "type", json!("static"));
                ok(app);
                assert_eq!(symbols(app), ["New Symbol", "Mark"], "{what}");
                let list = app.run("symbol.list", json!({})).unwrap();
                assert_eq!((&list["symbols"][1]["exportType"], &list["symbols"][1]["type"]), (&json!("graphic"), &json!("static")), "{what}");
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Mark"})).unwrap();
                assert_eq!(field(app, "type"), json!("static"), "{what}: reopens as set");
                cancel(app);
            },
        ),
        (
            "Align to Pixel Grid",
            || {
                let mut app = VectorcraftApp::new(Session::new(), Default::default());
                app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
                app.run("shape.rectangle", json!({"x": 10.3, "y": 10.6, "width": 30, "height": 20})).unwrap();
                app
            },
            |app, what| {
                app.run("ui.symbolOptions", json!({})).unwrap();
                assert_eq!(field(app, "alignToPixelGrid"), json!(false), "{what}: off for a new symbol");
                set_field(app, "alignToPixelGrid", json!(true));
                ok(app);
                let name = symbols(app)[0].clone();
                assert_eq!(app.run("symbol.list", json!({})).unwrap()["symbols"][0]["alignToPixelGrid"], true, "{what}");
                app.run("ui.symbolOptions", json!({"edit": true, "name": name})).unwrap();
                assert_eq!(field(app, "alignToPixelGrid"), json!(true), "{what}: reopens with the symbol's setting");
                set_field(app, "alignToPixelGrid", json!(false));
                ok(app);
                assert_eq!(app.run("symbol.list", json!({})).unwrap()["symbols"][0]["alignToPixelGrid"], false, "{what}");
            },
        ),
        (
            "the 9-slice guides",
            || {
                let mut app = one_rect();
                app.run("symbol.new", json!({"name": "Mark"})).unwrap();
                app
            },
            |app, what| {
                // Enable Guides for 9-Slice Scaling stores the guides (percent in the dialog) and reopens as set.
                assert!(app.run("symbol.list", json!({})).unwrap()["symbols"][0]["nineSlice"].is_null());
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Mark"})).unwrap();
                set_field(app, "nineSlice", json!(true));
                set_field(app, "sliceLeft", json!(20.0));
                ok(app);
                let nine = app.run("symbol.list", json!({})).unwrap()["symbols"][0]["nineSlice"].clone();
                assert_eq!(nine[0], json!(0.2), "{what}");
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Mark"})).unwrap();
                assert_eq!((field(app, "nineSlice"), field(app, "sliceLeft").as_f64()), (json!(true), Some(20.0)), "{what}: reopens as set");
                cancel(app);
                // Guides outside the art, and ones that are not whole percents, open as they are and come
                // back unchanged from OK; a field changed to a value past 100 % puts that guide outside.
                let guides = [-0.123456789, 1.5, 0.013, -2.75];
                app.run("symbol.options", json!({"name": "Mark", "nineSliceGuides": guides})).unwrap();
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Mark"})).unwrap();
                for (key, want) in [("sliceLeft", -12.3456789), ("sliceTop", 150.0), ("sliceRight", 1.3), ("sliceBottom", -275.0)] {
                    let shown = field(app, key).as_f64().unwrap_or(f64::NAN);
                    assert!((shown - want).abs() < 1e-9, "{what}: {key}: {shown}");
                }
                ok(app);
                assert_eq!(
                    app.run("symbol.list", json!({})).unwrap()["symbols"][0]["nineSlice"],
                    json!(guides),
                    "{what}: untouched guides stay exact"
                );
                app.run("ui.symbolOptions", json!({"edit": true, "name": "Mark"})).unwrap();
                set_field(app, "sliceRight", json!(-125.5));
                ok(app);
                let nine = app.run("symbol.list", json!({})).unwrap()["symbols"][0]["nineSlice"].clone();
                assert_eq!(nine, json!([-0.123456789, 1.5, -1.255, -2.75]), "{what}");
            },
        ),
        ("an empty name", one_rect, |app, what| {
            app.run("ui.symbolOptions", json!({})).unwrap();
            set_field(app, "name", json!(""));
            ok(app);
            assert_eq!(dialog_kind(app).as_deref(), Some(symbol_options::KIND), "{what}: the refused OK keeps the dialog open");
            assert!(symbols(app).is_empty(), "{what}: no symbol");
            cancel(app);
            assert_eq!(dialog_kind(app), None, "{what}");
            assert!(symbols(app).is_empty(), "{what}: Cancel makes no symbol");
        }),
        ("a taken name", leaf_and_dot, |app, what| {
            app.run("ui.symbolOptions", json!({"edit": true, "name": "Dot"})).unwrap();
            set_field(app, "name", json!("Leaf"));
            ok(app);
            assert_eq!(dialog_kind(app).as_deref(), Some(symbol_options::KIND), "{what}: the refused OK keeps the dialog open");
            assert_eq!(symbols(app), ["Leaf", "Dot"], "{what}: nothing renamed");
            cancel(app);
        }),
        ("New Symbol and F8's command", one_rect, |app, what| {
            app.run("ui.symbolOptions", json!({})).unwrap();
            let keyed = top(app).map(|(_, key, fields)| (key, fields)).expect("F8's command opens a dialog");
            let mut p = panel(one_rect());
            p.click("New Symbol");
            let clicked = top(&p.app()).map(|(_, key, fields)| (key, fields));
            assert_eq!(clicked, Some(keyed), "{what}: the button opens what the command opens");
            cancel(app);
            // With nothing selected, neither opens a dialog or makes a symbol.
            app.run("select.none", json!({})).unwrap();
            let e = app.run("ui.symbolOptions", json!({})).unwrap_err();
            assert!(e.contains("nothing selected"), "{what}: {e}");
            assert_eq!(dialog_kind(app), None, "{what}");
            cancel(&mut p.app());
            p.app().run("select.none", json!({})).unwrap();
            p.frame();
            assert!(!p.enabled("New Symbol"), "{what}: the button is off with nothing selected");
            assert!(symbols(app).is_empty() && symbols(&mut p.app()).is_empty(), "{what}: no symbol");
        }),
    ];
    for (what, setup, steps) in rows {
        steps(&mut windowed(setup()), what);
    }
}

/// The Control bar drops its rows by rank as it narrows: the symbol instances' controls (Edit
/// Symbol, Replace and Reset) leave as one group, by `rank::GROUP`, while the Transform link, which
/// leaves last, still shows.
#[test]
fn a_narrow_control_bar_drops_the_symbol_rows_before_the_transform_link() {
    /// Whether the bar `width` points wide shows Edit Symbol, Replace and the Transform link.
    fn shown_at(p: &mut Panel, width: f32) -> (bool, bool, bool) {
        p.room(vec2(width, 60.0));
        p.frame();
        (p.shows("Edit Symbol"), p.shows("Replace:"), p.shows("Transform"))
    }
    let mut app = leaf_and_dot();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
    let mut p = harness(app, whole_bar);
    assert_eq!(shown_at(&mut p, 4000.0), (true, true, true), "a wide bar shows the symbol controls and the Transform link");
    let left_out = (1..80).map(|step| 4000.0 - 50.0 * step as f32).find_map(|width| {
        let shown = shown_at(&mut p, width);
        (!shown.0 || !shown.1).then_some((width, shown))
    });
    let (width, (edit, replace, transform)) = left_out.expect("a narrow bar leaves the symbol controls out");
    assert!(!edit && !replace, "{width} pt: Edit Symbol and Replace leave together");
    assert!(transform, "{width} pt: the Transform link stays");
}

/// `ui.symbolOptions` takes `keepArt` only as true or false, and only for a new symbol.
#[test]
fn symbol_options_checks_keep_art() {
    let mut app = windowed(leaf_dot_and_rect().0);
    for bad in [json!("yes"), json!(1)] {
        let e = app.run("ui.symbolOptions", json!({ "keepArt": bad })).unwrap_err();
        assert!(e.contains("`keepArt` must be true or false"), "{bad}: {e}");
    }
    let e = app.run("ui.symbolOptions", json!({"edit": true, "name": "Dot", "keepArt": true})).unwrap_err();
    assert!(e.contains("only to a new symbol"), "{e}");
    assert_eq!(dialog_kind(&app), None);
    app.run("ui.symbolOptions", json!({"edit": true, "name": "Dot", "keepArt": false})).unwrap();
    assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND));
}

/// The bounds of the art on the symbol editing layer, rounded to 0.001 pt.
fn editing_art(app: &VectorcraftApp) -> Option<[f64; 4]> {
    let d = &app.session.active()?.doc;
    let layer = d.node(d.symbol_edit.as_ref()?.layer)?;
    let ids: Vec<NodeId> = layer.children()?.iter().map(|n| n.id).collect();
    let r = d.bounds_of(&ids, false)?;
    Some([r.x0, r.y0, r.x1, r.y1].map(|v| (v * 1000.0).round() / 1000.0))
}

/// Edit Symbol without an instance centers the symbol's art on the active artboard, and in a
/// document without artboards on the view's center, in a batch too.
#[test]
fn edit_symbol_from_the_panel_centers_the_art_on_the_active_artboard_or_the_view() {
    let mut app = leaf_and_dot();
    app.run("artboard.new", json!({"x": 500, "y": 0, "width": 200, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    crate::panels::artboards::select(&mut app, 1);
    app.run("symbol.edit", json!({"name": "Dot"})).unwrap();
    assert_eq!(editing_art(&app), Some([585.0, 35.0, 615.0, 65.0]));
    app.run("symbol.exitEditing", json!({})).unwrap();
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards.clear();
    // A view with no artboard to fit to is never fitted.
    if let Some(v) = app.view_mut() {
        (v.fitted, v.center) = (false, craft_geom::Point::new(1000.0, 1000.0));
    }
    app.run("symbol.edit", json!({"name": "Dot"})).unwrap();
    assert_eq!(editing_art(&app), Some([985.0, 985.0, 1015.0, 1015.0]));
    // A coordinate the call gives stays; the other is the view's.
    app.run("symbol.exitEditing", json!({})).unwrap();
    app.run("symbol.edit", json!({"name": "Dot", "x": 2000})).unwrap();
    assert_eq!(editing_art(&app), Some([1985.0, 985.0, 2015.0, 1015.0]));
    // A batch's symbol.edit step gets the view's center as well.
    app.run("symbol.exitEditing", json!({})).unwrap();
    app.run("command.batch", json!({"commands": [{"command": "symbol.edit", "params": {"name": "Dot"}}]})).unwrap();
    assert_eq!(editing_art(&app), Some([985.0, 985.0, 1015.0, 1015.0]));
    // An artboard an earlier step makes is there when the symbol.edit step runs.
    app.run("symbol.exitEditing", json!({})).unwrap();
    let steps = json!([
        {"command": "artboard.new", "params": {"x": 500, "y": 0, "width": 200, "height": 100}},
        {"command": "symbol.edit", "params": {"name": "Dot"}},
    ]);
    app.run("command.batch", json!({ "commands": steps })).unwrap();
    assert_eq!(editing_art(&app), Some([585.0, 35.0, 615.0, 65.0]));
}

/// `leaf_and_dot` in `view` with a selected 40 × 20 rectangle named "Art" and Leaf's instance
/// named "Placed": Layers rows that share no name with a symbol. Returns the rectangle and the
/// instance.
fn alt_drop_doc(view: &str) -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = leaf_and_dot();
    app.run("ui.panelView", json!({"panel": "symbols", "view": view})).unwrap();
    let shape = NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 120, "width": 40, "height": 20})).unwrap()["id"].as_u64().unwrap());
    name_object(&mut app, shape, "Art");
    let placed = instance_of(&app, "Leaf").expect("a Leaf instance");
    name_object(&mut app, placed, "Placed");
    (app, shape, placed)
}

/// A click on the footer's Symbol Options while a name is being typed in a row renames the symbol and opens the dialog on
/// its new name.
#[test]
fn a_footer_click_that_ends_a_rename_acts_on_the_new_name() {
    let mut p = clicked_b("smallList");
    p.key(Key::F2, Modifiers::NONE);
    p.type_text("Leaf");
    p.click("Symbol Options");
    let mut app = p.app();
    assert_eq!(symbols(&mut app), ["A", "Leaf", "C"]);
    assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND));
    assert_eq!(field(&app, "name"), json!("Leaf"));
}

/// An empty name, the symbol's own name and Escape keep the name and record no undo step. A name another symbol has is
/// refused with a message.
#[test]
fn a_rename_in_the_row_that_gives_no_new_name_changes_nothing() {
    for (typed, key, refused) in [(" ", Key::Enter, false), ("B", Key::Enter, false), ("Leaf", Key::Escape, false), ("C", Key::Enter, true)] {
        let mut p = clicked_b("smallList");
        let undo = undo_len(&p.app());
        p.app().ui.status.clear();
        p.key(Key::F2, Modifiers::NONE);
        p.type_text(typed);
        assert!(p.shows_value(typed), "{typed:?}: the rename field is open");
        p.key(key, Modifiers::NONE);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), ["A", "B", "C"], "{typed:?}");
        assert_eq!(undo_len(&app), undo, "{typed:?}");
        assert_eq!(app.ui.status.contains("already exists"), refused, "{typed:?}: {}", app.ui.status);
    }
}

/// A rename open in a row does not move into the symbol's tile when the view changes to Thumbnail View.
#[test]
fn a_rename_open_in_a_row_does_not_move_into_a_tile() {
    let mut p = clicked_b("smallList");
    p.key(Key::F2, Modifiers::NONE);
    p.type_text("Draft");
    assert!(p.shows_value("Draft"), "the rename field is open in the row");
    p.app().run("ui.panelView", json!({"panel": "symbols", "view": "thumbnail"})).unwrap();
    p.frame();
    assert!(p.shows("B") && !p.shows_value("Draft"), "the tile holds no field");
}

/// Art dragged from a Layers row and released with Alt (Option on macOS) held on a symbol's tile
/// or row, in each view, redefines that symbol and not the current one: its instances take the
/// art, the art becomes an instance of it, and no symbol is added, in one undo step.
#[test]
fn alt_art_drop_on_a_symbol_redefines_that_symbol_in_one_step() {
    for view in ["thumbnail", "smallList", "largeList"] {
        let (app, _, placed) = alt_drop_doc(view);
        let (leaf, dot) = (symbol_art(&app, "Leaf"), symbol_art(&app, "Dot"));
        let undo = undo_len(&app);
        let mut p = harness(app, art_and_symbols);
        p.drag("Art", "Leaf", Modifiers::ALT);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "{view}: no symbol added");
        assert_eq!(undo_len(&app), undo + 1, "{view}: one undo step");
        // The Leaf instance there was takes the 40 × 20 rectangle's shape, where the old art was square.
        let doc = app.session.active().unwrap().doc.clone();
        let shape = doc.node(placed).and_then(|n| n.geometric_bounds()).map(|b| b.width() / b.height());
        assert!(shape.is_some_and(|r| (r - 2.0).abs() < 1e-6), "{view}: Leaf is the dropped art: {shape:?}");
        assert!(Arc::ptr_eq(&dot, &symbol_art(&app, "Dot")), "{view}: the current symbol Dot is unchanged");
        assert_eq!(art(&app, "Leaf"), (2, 0), "{view}: the art became a Leaf instance");
        app.run("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&leaf, &symbol_art(&app, "Leaf")), "{view}: undo restores Leaf");
        assert_eq!(art(&app, "Leaf"), (1, 1), "{view}: undo restores the art");
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(art(&app, "Leaf"), (2, 0), "{view}: redo");
    }
}

/// Art released with Alt and Shift held on a symbol's tile or row, in each view, redefines that
/// symbol and stays ordinary art in its place, as Redefine Symbol with Shift leaves it, in one
/// undo step.
#[test]
fn alt_shift_art_drop_on_a_symbol_redefines_it_and_keeps_the_art() {
    for view in ["thumbnail", "smallList", "largeList"] {
        let (app, shape, placed) = alt_drop_doc(view);
        let leaf = symbol_art(&app, "Leaf");
        let undo = undo_len(&app);
        let mut p = harness(app, art_and_symbols);
        p.drag("Art", "Leaf", Modifiers::ALT | Modifiers::SHIFT);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "{view}: no symbol added");
        assert_eq!(undo_len(&app), undo + 1, "{view}: one undo step");
        let doc = app.session.active().unwrap().doc.clone();
        let ratio = doc.node(placed).and_then(|n| n.geometric_bounds()).map(|b| b.width() / b.height());
        assert!(ratio.is_some_and(|r| (r - 2.0).abs() < 1e-6), "{view}: Leaf is the dropped art: {ratio:?}");
        assert!(doc.node(shape).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })), "{view}: the art keeps its id as a path");
        assert_eq!(art(&app, "Leaf"), (1, 1), "{view}: the art stays ordinary art, not a Leaf instance");
        app.run("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&leaf, &symbol_art(&app, "Leaf")), "{view}: undo restores Leaf");
        assert_eq!(art(&app, "Leaf"), (1, 1), "{view}: undo leaves the art");
    }
}

/// An Alt drop that cannot redefine the symbol under the pointer changes nothing, makes no new
/// symbol and adds no undo step: art holding an instance of the symbol, which the redefine
/// refuses, a layer, and art released outside the list.
#[test]
fn an_alt_art_drop_that_cannot_redefine_changes_nothing() {
    let (app, _, _) = alt_drop_doc("thumbnail");
    let leaf = symbol_art(&app, "Leaf");
    let undo = undo_len(&app);
    let mut p = harness(app, art_and_symbols);
    let cases = [("a Leaf instance", "Placed", "Leaf"), ("a layer", "Layer 1", "Leaf"), ("art released outside the list", "Art", "Symbol Options")];
    for (case, from, to) in cases {
        p.drag(from, to, Modifiers::ALT);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "{case}: no symbol added");
        assert!(Arc::ptr_eq(&leaf, &symbol_art(&app, "Leaf")), "{case}: Leaf is unchanged");
        assert_eq!(undo_len(&app), undo, "{case}: no undo step");
    }
}
