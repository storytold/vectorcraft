use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::i18n::LangExt;
// PLAN: assumed paths for the framework and keymap types the table tests build events from.
use craft::behavior::{CancelReason, EditEvent, GestureId, Mixed, SelectionChange};
use craft::keymap::{Chord, Mods};
use craft::layers::ui::panel::{LayerColumn, LayerSelect, LayerToggle, LayersEvent};
use craft::layers::ui::tree::LayerRowKey;
use craft::layers::ui::tree::LayerTree;

/// A generated `<Kind>` name is translated where painted; an unnamed text object's text never
/// is, even when it reads like one.
#[test]
fn only_generated_names_are_translated() {
    let zh = crate::i18n::Lang::from_code("zh-hant").unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    let rect = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let text = run(&mut app, "text.create", json!({"x": 10, "y": 40, "text": "<Path>"}))["id"].as_u64().unwrap();
    let doc = &app.session.active().unwrap().doc;
    let names = |id: u64| {
        let n = doc.node(NodeId(id)).unwrap();
        (n.display_name(), model::painted_name(n, &n.display_name(), zh))
    };
    assert_eq!(names(text), ("<Path>".to_string(), "<Path>".to_string()));
    let (stored, painted) = names(rect);
    let inner = stored.trim_start_matches('<').trim_end_matches('>');
    assert_eq!(painted, format!("<{}>", crate::i18n::tr(zh, inner)));
}

#[test]
fn only_automatic_eps_page_names_are_localized() {
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    let mut doc = Document::new(100.0, 100.0);
    let page = doc.alloc_id();
    let authored = doc.alloc_id();
    let mut generated = Node::layer(page, "Layer 1", vectorcraft_doc::LayerColor::Preset(0));
    generated.extras_mut().auto_layer_name = Some(1);
    doc.layers = vec![Arc::new(Node::layer(authored, "Layer 1", vectorcraft_doc::LayerColor::Preset(0))), Arc::new(generated)];
    let bytes = vectorcraft_format::save_file(&doc);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    crate::io::open_bytes(&mut app, "layers.vectorcraft", &bytes, None).unwrap();
    let shown = |app: &VectorcraftApp, id| {
        let node = app.session.active().unwrap().doc.node(id).unwrap();
        model::painted_name(node, &node.display_name(), fr)
    };
    assert_eq!(shown(&app, page), "Calque 1");
    assert_eq!(shown(&app, authored), "Layer 1");
    app.run("layer.setProps", json!({"ids": [page.0], "visible": false, "preview": false})).unwrap();
    assert_eq!(shown(&app, page), "Calque 1");
    app.run("layer.setProps", json!({"ids": [page.0], "name": "Layer 1"})).unwrap();
    assert_eq!(shown(&app, page), "Layer 1");
    assert_eq!(shown(&app, authored), "Layer 1");
    assert!(app.session.active().unwrap().doc.node(page).unwrap().extras().auto_layer_name.is_none());
}

/// The key of a layer row.
// PLAN: assumed `RowId::Node(NodeId)` (document-panels-w7 model.rs).
fn layer_key(id: NodeId) -> LayerRowKey<RowId> {
    LayerRowKey::Layer(RowId::Node(id))
}

/// Runs `events` through the panel's event mapping, as the panel does after a pass.
// PLAN: assumed `rows::apply(app: &mut VectorcraftApp, events: Vec<LayersEvent<RowId>>)` (document-panels-w7).
fn feed(app: &mut VectorcraftApp, events: Vec<LayersEvent<RowId>>) {
    rows::apply(app, events);
}

/// Modifiers with only the named keys held.
// PLAN: assumed `Mods` has public `alt` and `cmd` fields and `Mods::NONE` (keymap).
fn mods(alt: bool, cmd: bool) -> Mods {
    let mut m = Mods::NONE;
    m.alt = alt;
    m.cmd = cmd;
    m
}

/// A press on `row`'s name that selects it with `mods` held.
fn select_with(app: &mut VectorcraftApp, row: NodeId, mods: Mods) {
    let mut select = LayerSelect::new(SelectionChange::Set(vec![RowId::Node(row)]), None);
    select.mods = mods;
    feed(app, vec![LayersEvent::Select(select)]);
}

/// Answers the newest open dialog (OK when `ok`, Cancel otherwise) and runs what the answer asks for.
fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, ok: bool) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            let Some(id) = host.open_dialogs().last().map(|d| d.id) else { return };
            if ok {
                host.confirm_by_id(ctx, id);
            } else {
                host.cancel_by_id(ctx, id);
            }
        });
    }
    crate::dialogs::host::pump(app, ctx);
}

/// The four target/appearance combinations remain distinct, with the appearance diamond clear of
/// the inner target ring in the theme's thin stroke.
#[test]
fn target_circle_marks_follow_targeted_and_styled() {
    use rows::{APPEARANCE_MARK, APPEARANCE_MARK_IN_RING, TARGET_RING, target_marks};
    assert_eq!(target_marks(false, false), (None, None));
    assert_eq!(target_marks(true, false), (Some(TARGET_RING), None));
    assert_eq!(target_marks(false, true), (None, Some(APPEARANCE_MARK)));
    assert_eq!(target_marks(true, true), (Some(TARGET_RING), Some(APPEARANCE_MARK_IN_RING)));
}

/// A document with two rectangles on one layer → (app, layer, [bottom, top]).
pub(super) fn two_rects() -> (VectorcraftApp, NodeId, [NodeId; 2]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let b = run(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut app, "select.none", json!({}));
    let layer = app.session.active().unwrap().doc.layers[0].id;
    (app, layer, [NodeId(a), NodeId(b)])
}

/// An eye or lock click with modifiers is `LayersEvent::CellClick`; the panel's rule turns it into
/// the "others" commands (Alt on an eye hides the others, Alt on a lock locks them, Cmd+Alt on an
/// eye switches the others between Outline and Preview), each in one undo step, and a second click
/// undoes the first's effect on every layer.
#[test]
fn column_events_reach_their_commands() {
    // (column, alt, cmd, clicked layer from the bottom, state after one click, state after two);
    // a state is (visible, locked, preview) per layer, bottom first.
    type State = [(bool, bool, bool); 3];
    const ALL: State = [(true, false, true); 3];
    let cases: [(LayerColumn, bool, bool, usize, State, State); 3] = [
        (LayerColumn::Visibility, true, false, 1, [(false, false, true), (true, false, true), (false, false, true)], ALL),
        (LayerColumn::Lock, true, false, 1, [(true, true, true), (true, false, true), (true, true, true)], ALL),
        (LayerColumn::Visibility, true, true, 0, [(true, false, true), (true, false, false), (true, false, false)], ALL),
    ];
    for (column, alt, cmd, clicked, once, twice) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("layer.new", &json!({})).unwrap();
        app.session.execute("layer.new", &json!({})).unwrap();
        let state = |app: &VectorcraftApp| -> Vec<(bool, bool, bool)> {
            let doc = &app.session.active().unwrap().doc;
            doc.layers.iter().map(|l| (l.visible, l.locked, !matches!(l.kind, NodeKind::Layer { preview: false, .. }))).collect()
        };
        let row = layer_key(app.session.active().unwrap().doc.layers[clicked].id);
        // Alt alone on an eye is the panel's own Show Only press; the other cases are the app's rule on a cell click.
        let event = |row: LayerRowKey<RowId>| match (column, alt, cmd) {
            (LayerColumn::Visibility, true, false) => LayersEvent::ShowOnly(row),
            _ => LayersEvent::cell_click(row, column, mods(alt, cmd)),
        };
        let click = |app: &mut VectorcraftApp| feed(app, vec![event(row.clone())]);
        let before = undo_len(&app);
        click(&mut app);
        assert_eq!(state(&app), once, "{column:?} alt={alt} cmd={cmd}");
        assert_eq!(undo_len(&app), before + 1, "one undo step");
        click(&mut app);
        assert_eq!(state(&app), twice, "{column:?} alt={alt} cmd={cmd}: the second click");
        assert_eq!(undo_len(&app), before + 2);
    }
}

/// A plain click on an eye (no modifiers) is no `CellClick` rule: only the modifier cases are.
/// Alt alone on a layer row's name adds its art to the selection; with Shift or Cmd it does not.
#[test]
fn row_events_reach_their_commands() {
    let (mut app, layer, [a, b]) = two_rects();
    select_with(&mut app, layer, mods(true, false));
    assert_eq!(app.session.active().unwrap().selection.objects, vec![a, b], "Alt selects the layer's art");
    app.session.execute("select.none", &json!({})).unwrap();
    select_with(&mut app, layer, mods(true, true));
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "Cmd+Alt is not the select-art gesture");
    select_with(&mut app, layer, mods(false, false));
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "a plain press selects no art");
}

/// The message of the confirmation open now, if one is.
fn asked(app: &VectorcraftApp) -> Option<String> {
    // PLAN: assumed `confirm::open_question(&VectorcraftApp) -> Option<(String, String, String)>` (widgets-w10, files-w20).
    crate::dialogs::confirm::open_question(app).map(|(message, _, _)| message)
}

/// `LayersEvent::Delete` on a layer holding art asks first, Cancel keeps it, and OK deletes it in
/// one undo step; hidden and locked art counts.
#[test]
fn deleting_a_layer_that_holds_art_asks_first() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let rect = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].as_u64().unwrap());
    run(&mut app, "select.none", json!({}));
    run(&mut app, "layer.setProps", json!({"ids": [rect.0], "visible": false, "locked": true}));
    let art = app.session.active().unwrap().doc.layers[0].id;
    run(&mut app, "layer.new", json!({}));
    let there = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(art).is_some();
    let ctx = app.ui_ctx.clone().unwrap();
    let question = Some("Delete this layer and its artwork?".to_string());
    feed(&mut app, vec![LayersEvent::Delete(vec![layer_key(art)])]);
    assert_eq!(asked(&app), question, "Delete asks");
    assert!(there(&app), "nothing is deleted before OK");
    answer(&mut app, &ctx, false);
    assert!(!app.any_dialog_open() && there(&app), "Cancel keeps the layer");
    let undo = undo_len(&app);
    feed(&mut app, vec![LayersEvent::Delete(vec![layer_key(art)])]);
    answer(&mut app, &ctx, true);
    let st = app.session.active().unwrap();
    assert!(!app.any_dialog_open() && st.doc.node(art).is_none() && st.doc.node(rect).is_none());
    assert_eq!((st.doc.layers.len(), st.history.undo.len()), (1, undo + 1), "one undo step");
    run(&mut app, "edit.undo", json!({}));
    assert!(there(&app));
}

/// The panel menu's Delete Selection (`ui.layerDelete`) asks once for several rows when one of
/// them is a layer with art, art in a sublayer included; an empty layer, a layer with only a
/// guide, and objects alone go at once, and `layer.delete` itself never asks.
#[test]
fn delete_selection_asks_only_for_layers_with_art() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let bottom = app.session.active().unwrap().doc.layers[0].id.0;
    let loose = id(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})));
    let outer = id(run(&mut app, "layer.new", json!({})));
    let sub = id(run(&mut app, "layer.newSublayer", json!({})));
    let nested = id(run(&mut app, "shape.ellipse", json!({"x": 50, "y": 50, "width": 20, "height": 20})));
    run(&mut app, "select.none", json!({}));
    let empty = id(run(&mut app, "layer.new", json!({"top": true})));
    let guided = id(run(&mut app, "layer.new", json!({"top": true})));
    run(&mut app, "guide.add", json!({"vertical": true, "pos": 50, "layer": guided}));
    run(&mut app, "select.none", json!({}));
    let exists = |app: &VectorcraftApp, id: u64| app.session.active().unwrap().doc.node(NodeId(id)).is_some();
    for (rows, what) in [(json!([empty]), "an empty layer"), (json!([guided]), "a layer with only a guide"), (json!([loose]), "an object")] {
        app.run("ui.layerDelete", json!({ "ids": rows })).unwrap();
        assert!(!app.any_dialog_open(), "{what} goes at once");
        assert!(!exists(&app, rows[0].as_u64().unwrap()), "{what} is deleted");
    }
    run(&mut app, "edit.undo", json!({}));
    // Art in a sublayer counts; the highlighted rows are the default, and a mixed selection asks once.
    run(&mut app, "layer.highlight", json!({"ids": [outer, loose]}));
    app.run("ui.layerDelete", json!({})).unwrap();
    assert_eq!(asked(&app).as_deref(), Some("Delete the selected items and their artwork?"));
    assert!(exists(&app, nested) && exists(&app, loose));
    answer(&mut app, &ctx, true);
    assert!(!exists(&app, outer) && !exists(&app, sub) && !exists(&app, nested) && !exists(&app, loose));
    assert!(!app.any_dialog_open(), "asked once");
    // A sublayer with art asks as a layer does.
    run(&mut app, "edit.undo", json!({}));
    app.run("ui.layerDelete", json!({ "id": sub })).unwrap();
    assert_eq!(asked(&app).as_deref(), Some("Delete this layer and its artwork?"));
    answer(&mut app, &ctx, false);
    // Scripts deleting with layer.delete are not asked.
    app.run("layer.delete", json!({ "ids": [outer] })).unwrap();
    assert!(!app.any_dialog_open() && !exists(&app, outer));
    assert!(exists(&app, bottom));
}

/// Rows `layer.delete` refuses are refused without a question, and OK deletes nothing once another
/// document is active.
#[test]
fn delete_selection_refusals_and_a_document_change() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}));
    let only = app.session.active().unwrap().doc.layers[0].id.0;
    let e = app.run("ui.layerDelete", json!({ "ids": [only] })).unwrap_err();
    assert!(e.contains("at least one layer") && !app.any_dialog_open(), "{e}");
    for bad in [json!({"ids": [999_999]}), json!({"id": "x"}), json!({"ids": 3}), json!({"confirmed": "yes"}), json!({"doc": -1})] {
        assert!(app.run("ui.layerDelete", bad.clone()).is_err() && !app.any_dialog_open(), "{bad}");
    }
    let art = run(&mut app, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}));
    app.run("ui.layerDelete", json!({ "ids": [art] })).unwrap();
    assert!(asked(&app).is_some());
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    answer(&mut app, &ctx, true);
    assert!(app.ui.status.contains("nothing was deleted"), "{}", app.ui.status);
    let first = &app.session.documents()[0].doc;
    assert!(first.node(NodeId(art)).is_some(), "the first document keeps the layer");
}

/// Delete in the rows on the panel's selection: what [`LayerTree::selection`] lists, as the rows
/// report it, answered OK when the panel asks.
fn delete_the_selected_rows(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let rows = DocLayers::new(app, app.session.active().unwrap()).selection().layers;
    feed(app, vec![LayersEvent::Delete(rows.into_iter().map(LayerRowKey::Layer).collect())]);
    answer(app, ctx, true);
}

/// A plain click on a ruler guide's row, after an object row in another layer made that layer
/// current, highlights only the guide's row, and Delete, the trash and the menu's Delete
/// Selection each delete the guide and keep both layers and the art (#10599).
#[test]
fn delete_after_a_guide_row_click_deletes_the_guide_not_the_current_layer() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let first = app.session.active().unwrap().doc.layers[0].id;
    run(&mut app, "guide.add", json!({"vertical": false, "pos": 50, "layer": first.0}));
    let second = NodeId(run(&mut app, "layer.new", json!({"top": true}))["id"].as_u64().unwrap());
    let rect = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].as_u64().unwrap());
    run(&mut app, "select.none", json!({}));
    let click_the_guide = |app: &mut VectorcraftApp| {
        select_with(app, rect, Mods::NONE);
        assert_eq!(app.session.active().unwrap().current_layer(), Some(second), "the object's row makes Layer 2 current");
        feed(app, vec![LayersEvent::Select(LayerSelect::new(SelectionChange::Set(vec![RowId::Guide(0)]), None))]);
        let st = app.session.active().unwrap();
        assert_eq!(vectorcraft_engine::cmd::guide_indexes(&st.doc, &st.selection.guides), [0], "the guide is selected");
        assert_eq!(DocLayers::new(app, st).selection().layers, [RowId::Guide(0)], "only the guide's row is highlighted");
    };
    let kept = |app: &VectorcraftApp, how: &str| {
        let st = app.session.active().unwrap();
        assert!(st.doc.ruler_guides().is_empty(), "{how} deletes the guide");
        assert!([first, second, rect].iter().all(|id| st.doc.node(*id).is_some()), "{how} keeps both layers and the art");
        assert!(!app.any_dialog_open(), "{how} asks nothing");
    };

    click_the_guide(&mut app);
    delete_the_selected_rows(&mut app, &ctx);
    kept(&app, "Delete");

    for how in ["The trash", "Delete Selection"] {
        run(&mut app, "edit.undo", json!({}));
        click_the_guide(&mut app);
        let (id, params) = match how {
            "The trash" => controls::footer_pick(&DocLayers::new(&app, app.session.active().unwrap()), controls::DELETE, Mods::NONE).unwrap(),
            _ => ("ui.layerDelete".to_string(), json!({})),
        };
        app.run(&id, params).unwrap();
        answer(&mut app, &ctx, true);
        kept(&app, how);
    }
}

/// With a blend selected and no row highlighted, Delete in the rows deletes the blend its spine's
/// row stands for, not the current layer, and that row alone is highlighted.
#[test]
fn delete_on_a_spine_row_deletes_the_blend_not_the_current_layer() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let blend = NodeId(app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap());
    let st = app.session.active().unwrap();
    assert!(st.highlighted_rows().is_empty() && st.current_layer() == Some(layer));
    assert_eq!(DocLayers::new(&app, st).selection().layers, [RowId::Spine(blend)], "only the spine's row is highlighted");
    delete_the_selected_rows(&mut app, &ctx);
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(blend).is_none(), "Delete deletes the blend");
    assert!(doc.node(layer).is_some(), "Delete keeps the current layer");
}

/// Mask editing lists only the mask's layer, and ending it lists the rows again.
#[test]
fn mask_editing_lists_only_the_mask() {
    let (mut app, _, [a, _]) = two_rects();
    let before = listed_ids(&app).len();
    app.session.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    app.session.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert_eq!(listed_ids(&app).len(), 1, "editing the new mask lists one row");
    app.session.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert_eq!(listed_ids(&app).len(), before, "the rows are listed again");
}

/// The object rows the panel lists for the active document, top down, with their depths.
pub(super) fn listed_ids(app: &VectorcraftApp) -> Vec<(NodeId, usize)> {
    fn walk(tree: &DocLayers, parent: Option<&RowId>, depth: usize, out: &mut Vec<(NodeId, usize)>) {
        for id in tree.children(parent) {
            if let RowId::Node(n) = &id
                && tree.listed(&id, &LayerFilter::default())
            {
                out.push((*n, depth));
            }
            if tree.is_open(&id) {
                walk(tree, Some(&id), depth + 1, out);
            }
        }
    }
    let tree = DocLayers::new(app, app.session.active().unwrap());
    let mut out = Vec::new();
    walk(&tree, None, 0, &mut out);
    out
}

/// Layer 1 holding rectangle `c` and a sublayer holding rectangle `a` and a group of
/// rectangle `b`, every row open, nothing selected → (app, [layer, sub, g, b, a, c]): the rows
/// top down.
pub(super) fn nested() -> (VectorcraftApp, [NodeId; 6]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    run(&mut app, "file.new", json!({"width": 400, "height": 400}));
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let c = id(run(&mut app, "shape.rectangle", json!({"x": 300, "y": 0, "width": 20, "height": 20})));
    let sub = id(run(&mut app, "layer.newSublayer", json!({"name": "Sub"})));
    let a = id(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})));
    let b = id(run(&mut app, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20})));
    run(&mut app, "select.set", json!({"ids": [b.0]}));
    let g = id(run(&mut app, "object.group", json!({})));
    run(&mut app, "select.none", json!({}));
    expand(&mut app, &json!({})).unwrap();
    (app, [layer, sub, g, b, a, c])
}

pub(super) fn rows_of(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.active().unwrap().highlighted_rows()
}

/// The rows of an open document list by depth, and a ruler guide node gets no object row.
#[test]
fn rows_list_by_depth_and_ruler_guide_nodes_get_no_object_row() {
    let (app, [layer, sub, g, b, a, c]) = nested();
    assert_eq!(listed_ids(&app), [(layer, 0), (sub, 1), (g, 2), (b, 3), (a, 2), (c, 1)]);

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let rect = NodeId(app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    expand(&mut app, &json!({})).unwrap();
    let st = app.session.active_mut().unwrap();
    let doc = Arc::make_mut(&mut st.doc);
    let (first, second) = (doc.layers[0].id, doc.add_layer(Some("Guides only")));
    for l in [first, second] {
        let g = Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None });
        doc.insert(Some(l), usize::MAX, g).unwrap();
    }
    let ids: Vec<NodeId> = listed_ids(&app).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [second, first, rect]);
}

/// A horizontal and a vertical ruler guide's rows each show a glyph of their own, in place of the
/// guide kind's ruler, and both glyphs are in the app's icon set.
#[test]
fn horizontal_and_vertical_guide_rows_show_their_own_drawn_glyphs() {
    use craft::ui::primitives::has_icon;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("guide.add", &json!({"vertical": false, "pos": 40})).unwrap();
    app.session.execute("guide.add", &json!({"vertical": true, "pos": 60})).unwrap();
    let st = app.session.active().unwrap();
    let rows = LayerRows::new(&app, st);
    let icon_of = |vertical: bool| {
        let i = st.doc.ruler_guides().iter().position(|g| g.vertical == vertical).unwrap();
        rows.info(&RowId::Guide(i)).icon.unwrap_or_else(|| panic!("the vertical: {vertical} guide row has no glyph of its own"))
    };
    let (across, down) = (icon_of(false), icon_of(true));
    assert_ne!(across, down, "the two kinds of guide rows look alike");
    crate::icons::register();
    for icon in [&across, &down] {
        assert!(has_icon(icon), "{icon:?} is in no icon set, so the row draws nothing");
    }
}

/// The undo steps of the active document.
pub(super) fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

fn toggle_rows(app: &mut VectorcraftApp, column: LayerColumn, rows: &[NodeId], edit: EditEvent<bool>) {
    feed(app, vec![LayersEvent::Toggle(LayerToggle::new(rows.iter().copied().map(layer_key).collect(), column, edit))]);
}

/// Read each node's own state, including the two objects inside the first layer.
fn own_toggle_state(app: &VectorcraftApp, rows: [NodeId; 4], column: LayerColumn) -> [bool; 4] {
    let doc = &app.session.active().unwrap().doc;
    rows.map(|id| {
        let node = doc.node(id).unwrap();
        if column == LayerColumn::Visibility { node.visible } else { node.locked }
    })
}

#[test]
fn separately_reported_eye_and_lock_rows_stay_changed_through_release_and_one_undo() {
    for (column, prop, on) in [(LayerColumn::Visibility, "visible", false), (LayerColumn::Lock, "locked", true)] {
        let (mut app, layer, [a, b]) = two_rects();
        let last = NodeId(app.run("layer.new", json!({"top": true})).unwrap()["id"].as_u64().unwrap());
        app.run("layer.setProps", json!({"ids": [b.0], prop: on})).unwrap();
        let rows = [layer, a, b, last];
        let initial = [!on, !on, on, !on];
        let before = undo_len(&app);
        let id = GestureId::new(1);
        toggle_rows(&mut app, column, &[layer], EditEvent::begin(id, Mixed::Same(!on), "Sweep".into(), None));
        toggle_rows(&mut app, column, &[layer], EditEvent::update(id, on));
        assert_eq!(own_toggle_state(&app, rows, column), [on, !on, on, !on]);
        toggle_rows(&mut app, column, &[a, b], EditEvent::update(id, on));
        assert_eq!(own_toggle_state(&app, rows, column), [on, on, on, !on]);
        toggle_rows(&mut app, column, &[last], EditEvent::update(id, on));
        assert_eq!(own_toggle_state(&app, rows, column), [on; 4]);
        assert_eq!(undo_len(&app), before);
        toggle_rows(&mut app, column, &[layer], EditEvent::commit(id, Mixed::Same(!on), on));
        assert_eq!(own_toggle_state(&app, rows, column), [on; 4]);
        assert_eq!(undo_len(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(own_toggle_state(&app, rows, column), initial);
    }
}

#[test]
fn cancelling_a_sweep_restores_mixed_flags_and_the_next_click_only_edits_its_row() {
    let (mut app, layer, [a, b]) = two_rects();
    let column = LayerColumn::Visibility;
    let last = NodeId(app.run("layer.new", json!({"top": true})).unwrap()["id"].as_u64().unwrap());
    app.run("layer.setProps", json!({"ids": [b.0], "visible": false})).unwrap();
    let rows = [layer, a, b, last];
    let before = undo_len(&app);
    let id = GestureId::new(1);
    toggle_rows(&mut app, column, &[layer], EditEvent::begin(id, Mixed::Same(true), "Sweep".into(), None));
    toggle_rows(&mut app, column, &[layer, a], EditEvent::update(id, false));
    toggle_rows(&mut app, column, &[b, last], EditEvent::update(id, false));
    assert_eq!(own_toggle_state(&app, rows, column), [false; 4]);
    toggle_rows(&mut app, column, &[layer, a, last], EditEvent::cancel(id, CancelReason::Escape, Some(Mixed::Same(true))));
    toggle_rows(&mut app, column, &[b], EditEvent::cancel(id, CancelReason::Escape, Some(Mixed::Same(false))));
    assert_eq!(own_toggle_state(&app, rows, column), [true, true, false, true]);
    assert_eq!(undo_len(&app), before);
    assert!(!app.session.in_interaction());
    toggle_rows(&mut app, column, &[a], EditEvent::set(Mixed::Same(true), false, "Visibility".into(), None));
    assert_eq!(own_toggle_state(&app, rows, column), [true, false, false, true]);
    assert_eq!(undo_len(&app), before + 1);
}

/// The lock key pressed while a drag down the eye column runs changes no lock and leaves the drag's rows to its release.
#[test]
fn a_key_toggle_during_a_sweep_leaves_the_sweep_its_rows() {
    let (mut app, layer, [a, b]) = two_rects();
    let rows = [layer, a, b, a];
    let before = undo_len(&app);
    let id = GestureId::new(1);
    toggle_rows(&mut app, LayerColumn::Visibility, &[a], EditEvent::begin(id, Mixed::Same(true), "Sweep".into(), None));
    toggle_rows(&mut app, LayerColumn::Visibility, &[a, b], EditEvent::update(id, false));
    toggle_rows(&mut app, LayerColumn::Lock, &[layer], EditEvent::set(Mixed::Same(false), true, "Lock".into(), None));
    assert_eq!(own_toggle_state(&app, rows, LayerColumn::Lock), [false; 4]);
    assert_eq!(undo_len(&app), before, "the drag is still on");
    toggle_rows(&mut app, LayerColumn::Visibility, &[a], EditEvent::commit(id, Mixed::Same(true), false));
    assert_eq!(own_toggle_state(&app, rows, LayerColumn::Visibility), [true, false, false, false]);
    assert_eq!(undo_len(&app), before + 1);
}

#[test]
fn a_sweep_release_does_not_apply_to_the_next_document() {
    let (mut app, layer, [a, _]) = two_rects();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let other = app.session.active().unwrap().doc.layers[0].id;
    let column = LayerColumn::Lock;
    let id = GestureId::new(1);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let before = undo_len(&app);
    toggle_rows(&mut app, column, &[layer], EditEvent::begin(id, Mixed::Same(false), "Lock".into(), None));
    toggle_rows(&mut app, column, &[layer], EditEvent::update(id, true));
    toggle_rows(&mut app, column, &[a], EditEvent::update(id, true));
    app.run("document.activate", json!({"index": 1})).unwrap();
    let other_before = undo_len(&app);
    toggle_rows(&mut app, column, &[other], EditEvent::commit(id, Mixed::Same(false), true));
    assert!(!app.session.active().unwrap().doc.node(other).unwrap().locked);
    assert_eq!(undo_len(&app), other_before);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(layer).unwrap().locked && doc.node(a).unwrap().locked);
    assert_eq!(undo_len(&app), before + 1);
}

/// Cmd+Alt+L pressed through the key stage opens Layer Options for a new layer on the host, as
/// Alt-clicking New Layer does; OK adds the layer, Cancel adds none, and Cmd+L adds one with no
/// dialog.
#[test]
fn cmd_alt_l_opens_new_layer_options() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let layers = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers.len();
    // PLAN: assumed `Chord::parse(&str) -> Option<Chord>` and `Chord::to_egui_shortcut() -> egui::KeyboardShortcut`.
    let press = |app: &mut VectorcraftApp, chord: &str| {
        let shortcut = Chord::parse(chord).unwrap().to_egui_shortcut();
        let key = |pressed| egui::Event::Key { key: shortcut.logical_key, physical_key: None, pressed, repeat: false, modifiers: shortcut.modifiers };
        // A keyboard's tap: a second press with no release between is a repeat.
        crate::tests::synthetic::key_frame(app, &ctx, vec![key(true), key(false)]);
    };
    let open = |app: &VectorcraftApp| app.dialogs().map(|d| d.with(|host| host.open_dialogs())).unwrap_or_default();
    // The window's first frame builds its keymap.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+Alt+L");
    let dialogs = open(&app);
    assert_eq!(dialogs.len(), 1, "one dialog opens");
    assert_eq!(dialogs[0].fields.as_ref().and_then(|f| f.get("mode")), Some(&json!("new")), "Layer Options for a new layer");
    assert_eq!(layers(&app), 1, "nothing is added before OK");
    answer(&mut app, &ctx, false);
    assert_eq!(layers(&app), 1, "Cancel adds none");
    // The dialog showed in the frame of its key: the next frame draws the window without it.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+Alt+L");
    answer(&mut app, &ctx, true);
    assert_eq!(layers(&app), 2, "OK adds the layer");
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+L");
    assert!(open(&app).is_empty(), "Cmd+L opens no dialog");
    assert_eq!(layers(&app), 3, "and adds a layer");
}

/// `ui.layersFilter` reads its lists by name in the popup's order, keeps a list it is not given,
/// and changes nothing when a list holds anything else.
#[test]
fn the_filter_command_reads_its_lists_by_name() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let r = app.run("ui.layersFilter", json!({"objects": ["guides", "paths", "paths"], "layers": ["hidden"]})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": ["hidden"]}));
    let r = app.run("ui.layersFilter", json!({"layers": []})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": []}));
    for bad in [json!({"objects": ["paths", "layers"]}), json!({"objects": "paths"}), json!({"objects": [], "layers": ["visible"]})] {
        let e = app.run("ui.layersFilter", bad.clone()).unwrap_err();
        let key = if bad["layers"].is_null() { "objects" } else { "layers" };
        assert!(e.starts_with(&format!("`{key}` must be an array of these names: ")), "{bad}: {e}");
    }
    assert_eq!(app.run("ui.layersFilter", json!({})).unwrap(), json!({"objects": ["paths", "guides"], "layers": []}), "unchanged");
}

/// Others actions (Hide Others / Lock Others) retain all multiselected layers.
#[test]
fn context_menu_others_actions_preserve_multiselected_layers() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    app.session.execute("layer.new", &json!({})).unwrap();
    app.session.execute("layer.new", &json!({})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 3);
    let l1 = doc.layers[0].id.0;
    let l2 = doc.layers[1].id.0;

    // Hide Others with multiselection [l1, l2] hides only l3.
    let (hide_cmd, hide_params, hide_enabled) = super::rows::multi_others_action(doc, &[l1, l2], true);
    assert_eq!(hide_cmd, "layer.hideOthers");
    assert!(hide_enabled);
    assert_eq!(hide_params["ids"], json!([l1, l2]));

    // Lock Others with multiselection [l1, l2] locks only l3.
    let (lock_cmd, lock_params, lock_enabled) = super::rows::multi_others_action(doc, &[l1, l2], false);
    assert_eq!(lock_cmd, "layer.lockOthers");
    assert!(lock_enabled);
    assert_eq!(lock_params["ids"], json!([l1, l2]));
}

/// Context menu Others action resolves an object row to its holding top-level layer.
#[test]
fn context_menu_others_actions_object_row_resolves_to_holding_layer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    // Layer 1 (current) holding a rectangle.
    let rect = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let rect_id = rect["id"].as_u64().unwrap();

    // Create Layer 2 and hide it.
    let l2 = app.session.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("layer.setProps", &json!({"ids": [l2], "visible": false})).unwrap();

    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 2);

    // Right-clicking the object in Layer 1: Layer 1 is visible, Layer 2 is hidden.
    // There are no other visible layers, so the action should be Show All Layers, enabled.
    let (hide_cmd, _hide_params, hide_enabled) = super::rows::multi_others_action(doc, &[rect_id], true);
    assert_eq!(hide_cmd, "layer.showAll");
    assert!(hide_enabled, "Show All Layers is enabled because Layer 2 is hidden");

    // Now make Layer 2 visible, but lock it.
    app.session.execute("layer.setProps", &json!({"ids": [l2], "visible": true, "locked": true})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    // Right-clicking the object in Layer 1: Layer 1 is unlocked, Layer 2 is locked.
    // There are no other unlocked layers, so the action should be Unlock All Layers, enabled.
    let (lock_cmd, _lock_params, lock_enabled) = super::rows::multi_others_action(doc, &[rect_id], false);
    assert_eq!(lock_cmd, "layer.unlockAll");
    assert!(lock_enabled, "Unlock All Layers is enabled because Layer 2 is locked");
}

/// Context menu Show/Unlock All Layers are enabled when sublayers are hidden or locked.
#[test]
fn context_menu_others_actions_sublayer_state_enables_all_commands() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 1);
    let l1 = doc.layers[0].id.0;

    // Create a sublayer in Layer 1.
    let sub = app.session.execute("layer.newSublayer", &json!({"parent": l1})).unwrap()["id"].as_u64().unwrap();

    // Case 1: Sublayer is hidden while top layer is visible.
    app.session.execute("layer.setProps", &json!({"ids": [sub], "visible": false})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let (hide_cmd, _, hide_enabled) = super::rows::multi_others_action(doc, &[l1], true);
    assert_eq!(hide_cmd, "layer.showAll");
    assert!(hide_enabled, "hidden sublayer enables Show All Layers");

    // Case 2: Sublayer is visible, but locked while top layer is unlocked.
    app.session.execute("layer.setProps", &json!({"ids": [sub], "visible": true, "locked": true})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let (lock_cmd, _, lock_enabled) = super::rows::multi_others_action(doc, &[l1], false);
    assert_eq!(lock_cmd, "layer.unlockAll");
    assert!(lock_enabled, "locked sublayer enables Unlock All Layers");
}

#[test]
fn layer_row_footer_drops_after_next_document_leave_the_new_document_alone() {
    use crate::tests::panel_harness::Panel;
    use craft::layers::ui::panel::{LayersDrag, document_hash};
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    for (button, deletes) in [("Delete Selection", true), ("Create New Layer", false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let mut setup = |x| {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let source = app.session.active().unwrap().doc.layers[0].id;
            name_row(&mut app, source, "Dragged Layer");
            app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 30})).unwrap();
            app.run("layer.new", json!({"name": "Other Layer"})).unwrap();
            let st = app.session.active().unwrap();
            ((st.uid, st.reverts), source)
        };
        let (first_doc, first_layer) = setup(10);
        let (second_doc, second_layer) = setup(60);
        assert_eq!(first_layer, second_layer, "the documents have different layers with the same local ID");
        assert!(app.session.set_active(0));

        let mut panel = Panel::new(app, show);
        let from = panel.rect_role("Dragged Layer", Role::TREE_ITEM).center();
        let to = panel.rect(button).center();
        panel.drag_hold_role("Dragged Layer", Role::TREE_ITEM, to - from);
        assert!(drag::mark(panel.ctx()).is_some(), "{button} accepts a drag from its own list");
        panel.key(Key::F6, Modifiers::COMMAND);
        {
            let app = panel.app();
            let st = app.session.active().unwrap();
            assert_eq!((st.uid, st.reverts), second_doc);
        }
        let carried = drag::active::<LayersDrag<RowId>>(panel.ctx()).expect("the shortcut leaves the drag held");
        assert_eq!(carried.document(), Some(document_hash(first_doc)));
        assert!(drag::mark(panel.ctx()).is_none(), "{button} rejects a drag belonging to another document");
        panel.release();
        assert_eq!(panel.app().session.active().unwrap().doc.layers.len(), 2);
        assert!(crate::dialogs::confirm::open_question(&panel.app()).is_none());

        panel.drag("Dragged Layer", button, Modifiers::NONE);
        if deletes {
            assert!(crate::dialogs::confirm::open_question(&panel.app()).is_some(), "a same-document drop still asks to delete its layer");
        } else {
            assert_eq!(panel.app().session.active().unwrap().doc.layers.len(), 3, "a same-document drop still duplicates its layer");
        }
    }
}

/// Whether object `id` in the active document has a basic appearance.
fn basic(app: &VectorcraftApp, id: NodeId) -> bool {
    app.session.active().unwrap().doc.node(id).unwrap().appearance.is_basic()
}

/// The row of an object with an effect has no effects arrow or fx badge, as the panel lists no effects under it: its
/// target circle shows the additional appearance, and the Effects filter lists only that object (#12825).
#[test]
fn an_object_with_an_effect_has_no_effects_arrow_or_badge() {
    use crate::tests::panel_harness::Panel;
    use craft::layers::ui::filter::FilterObject;
    use craft::ui::contract::Role;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("effect.apply", json!({"ids": [a.0], "effect": "stylize.dropShadow"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!basic(&app, a) && basic(&app, b), "only A has the effect");

    let mut panel = Panel::new(app, show);
    let badge = craft::layers::testing::fx_badge_rect(panel.ctx(), panel.node_role("A", Role::TREE_ITEM));
    let arrow = ["Expand effects A", "Collapse effects A"].map(|name| panel.shows(name));
    assert_eq!((badge, arrow), (None, [false, false]), "A's row has no fx badge and no effects arrow");
    let additional = "Target appearance: not targeted, additional appearance or transparency";
    assert_eq!(panel.description("Target A").as_deref(), Some(additional), "the target circle shows the appearance");

    panel.app().ui.layers_ui.filter.objects = vec![FilterObject::Effects];
    panel.frame();
    assert!(panel.shows("Target A") && !panel.shows("Target B"), "the Effects filter lists the object with the effect");
}

/// A target circle dropped on Delete Selection reduces its row's appearance to a basic appearance and keeps the row;
/// Create New Layer refuses it. Neither button takes a paint or the selected art dragged from a panel.
#[test]
fn delete_selection_reduces_a_dropped_appearance_to_basic() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("appearance.addFill", json!({"ids": [a.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!basic(&app, a) && basic(&app, b));
    let rows = rows_of(&app);
    let mut panel = Panel::new(app, drag_sources_and_layers);

    for (name, role) in [("Dragged paint", Role::LIST_ITEM), ("Dragged art", Role::LIST_ITEM), ("Target A", Role::BUTTON)] {
        for button in ["Delete Selection", "Create New Layer"] {
            if name == "Target A" && button == "Delete Selection" {
                continue;
            }
            let from = panel.rect_role(name, role).center();
            let to = panel.rect(button).center();
            panel.drag_hold_role(name, role, to - from);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "{name} carries its payload");
            assert!(drag::mark(panel.ctx()).is_none(), "{button} refuses {name}");
            let history = undo_len(&panel.app());
            panel.release();
            let app = panel.app();
            assert_eq!(undo_len(&app), history, "{name} on {button} makes no edit");
            assert!(!basic(&app, a) && rows_of(&app) == rows, "{name} on {button} leaves the rows as they were");
        }
    }

    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect("Delete Selection").center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "Delete Selection takes a target circle's appearance");
    let history = undo_len(&panel.app());
    panel.release();
    let app = panel.app();
    assert!(basic(&app, a) && basic(&app, b), "the dropped appearance is reduced to a basic appearance");
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(rows_of(&app), rows, "the row is not deleted");
    assert!(crate::dialogs::confirm::open_question(&app).is_none());
}

/// Delete Selection refuses an appearance carried over from another document: held across Next Document and
/// released on the trash, it leaves the object with the same ID there as it was.
#[test]
fn delete_selection_refuses_an_appearance_from_another_document() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let (app, [a, _]) = two_documents_with_a_styled();
    let first = app.session.active().unwrap().uid;
    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect("Delete Selection").center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "Delete Selection takes an appearance from its own document");

    panel.key(Key::F6, Modifiers::COMMAND);
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_ne!(st.uid, first, "Next Document switches documents during the drag");
        st.history.undo.len()
    };
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { document, source, .. }) if *document == first && *source == a));
    assert!(drag::mark(panel.ctx()).is_none(), "Delete Selection refuses an appearance from another document");
    panel.release();
    {
        let app = panel.app();
        assert!(!basic(&app, a), "the object with the same ID keeps its appearance");
        assert_eq!(undo_len(&app), history, "the foreign drop makes no edit");
    }

    panel.drag("Target A", "Delete Selection", Modifiers::NONE);
    assert!(basic(&panel.app(), a), "a drag within the new document still reduces the appearance");
}

/// The footer's layer count is in the accessibility tree, and it follows the document's layers.
#[test]
fn the_footer_counts_the_layers() {
    use crate::tests::panel_harness::Panel;
    let (app, _, _) = two_rects();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("1 Layer"));
    panel.app().session.execute("layer.new", &json!({})).unwrap();
    panel.frame();
    assert!(panel.shows("2 Layers") && !panel.shows("1 Layer"));
}

#[test]
fn footer_disables_unavailable_actions_and_enables_valid_targets() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.enabled("Locate Object"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
    assert!(!panel.enabled("Delete Selection"));

    panel.app().session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    panel.frame();
    assert!(panel.enabled("Locate Object"));
    assert!(panel.enabled("Make/Release Clipping Mask"));

    panel.app().session.execute("layer.new", &json!({})).unwrap();
    panel.frame();
    assert!(panel.enabled("Delete Selection"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
}

/// Names object `id` `name`, so its target circle is "Target {name}".
pub(super) fn name_row(app: &mut VectorcraftApp, id: NodeId, name: &str) {
    app.session.execute("layer.setProps", &json!({"ids": [id.0], "name": name})).unwrap();
}

/// A row dragged over a locked layer's row shows no drop mark, and the release moves nothing, as
/// `layer.move` refuses it; over an unlocked layer's row it shows the box and goes in.
#[test]
fn a_row_dragged_onto_a_locked_layer_shows_no_mark() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag::{self, DropMark};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let source = app.session.active().unwrap().doc.layers[0].id;
    name_row(&mut app, source, "Source");
    let a = id(run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})));
    let b = id(run(&mut app, "shape.rectangle", json!({"x": 60, "y": 10, "width": 30, "height": 30})));
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let group = id(run(&mut app, "object.group", json!({})));
    name_row(&mut app, group, "Moved");
    run(&mut app, "select.none", json!({}));
    let new_layer = |app: &mut VectorcraftApp, name: &str| {
        run(app, "layer.new", json!({}));
        let layer = app.session.active().unwrap().current_layer().unwrap();
        name_row(app, layer, name);
        run(app, "shape.rectangle", json!({"x": 120, "y": 120, "width": 30, "height": 30}));
        run(app, "select.none", json!({}));
        layer
    };
    let open = new_layer(&mut app, "Open");
    let locked = new_layer(&mut app, "Locked");
    run(&mut app, "layer.setProps", json!({"ids": [locked.0], "locked": true}));
    expand(&mut app, &json!({})).unwrap();
    let parent = |panel: &Panel| panel.app().session.active().unwrap().doc.parent_of(group);

    let mut panel = Panel::new(app, show);
    let history = undo_len(&panel.app());
    let row = |panel: &mut Panel, name: &str| panel.rect_role(name, Role::TREE_ITEM).center();
    let (from, to) = (row(&mut panel, "Moved"), row(&mut panel, "Locked"));
    panel.drag_hold_between(from, to);
    assert!(drag::active::<craft::layers::ui::panel::LayersDrag<RowId>>(panel.ctx()).is_some(), "the group row is held");
    assert!(drag::mark(panel.ctx()).is_none(), "the locked layer's row shows no mark");
    panel.release();
    assert_eq!(parent(&panel), Some(source), "the group stays in its layer");
    assert_eq!(undo_len(&panel.app()), history, "the refused drop records no step");

    let (from, to) = (row(&mut panel, "Moved"), row(&mut panel, "Open"));
    panel.drag_hold_between(from, to);
    assert!(matches!(drag::mark(panel.ctx()), Some(DropMark::Into(_))), "the unlocked layer's row takes the group with a box");
    panel.release();
    assert_eq!(parent(&panel), Some(open));
}

#[test]
fn a_selection_square_drop_after_next_document_leaves_the_new_artwork_in_place() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut setup = |x| {
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let source = app.session.active().unwrap().doc.layers[0].id;
        name_row(&mut app, source, "Source");
        let id = app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
        let dst = app.run("layer.new", json!({"name": "Destination"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let st = app.session.active().unwrap();
        ((st.uid, st.reverts), NodeId(id), source, NodeId(dst))
    };
    let (first_doc, first, _, _) = setup(10);
    let (second_doc, second, source, destination) = setup(60);
    assert_eq!(first, second, "the documents have different rectangles with the same local ID");
    assert!(app.session.set_active(0));

    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Select art of Source", Role::BUTTON).center();
    let to = panel.rect("Destination").center();
    panel.drag_hold_role("Select art of Source", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the destination accepts artwork in its own document");
    panel.key(Key::F6, Modifiers::COMMAND);
    {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), second_doc);
    }
    let carried = drag::active::<cells::ArtDrag>(panel.ctx()).expect("the shortcut leaves the drag held");
    assert_eq!((carried.document, carried.ids.as_slice()), (first_doc, &[first][..]));
    assert!(drag::mark(panel.ctx()).is_none(), "the destination rejects the foreign artwork");
    panel.release();
    let layer = |app: &VectorcraftApp| app.session.active().unwrap().doc.layer_of(second);
    assert_eq!(layer(&panel.app()), Some(source), "the same-ID rectangle in this document has not moved");

    panel.drag("Select art of Source", "Destination", Modifiers::NONE);
    assert_eq!(layer(&panel.app()), Some(destination), "a same-document selection-square drag still moves the rectangle");
}

#[test]
fn a_selection_square_drop_after_file_revert_leaves_the_restored_artwork_in_place() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::Modifiers;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let source = app.session.active().unwrap().doc.layers[0].id;
    name_row(&mut app, source, "Source");
    let rect = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
    let destination = NodeId(app.run("layer.new", json!({"name": "Destination"})).unwrap()["id"].as_u64().unwrap());
    let folder = vectorcraft_testkit::TempDir::new("layers-art-drag-revert");
    let path = folder.join("drawing.vectorcraft");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("shape.rectangle", json!({"x": 120, "y": 30, "width": 30, "height": 30})).unwrap();
    app.run("select.set", json!({"ids": [rect.0]})).unwrap();

    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Select art of Source", Role::BUTTON).center();
    let to = panel.rect("Destination").center();
    panel.drag_hold_role("Select art of Source", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the destination accepts the selected artwork before the revert");
    let opening = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };

    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.frame();
    {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), (opening.0, opening.1 + 1));
    }
    assert!(drag::active::<cells::ArtDrag>(panel.ctx()).is_some(), "the revert leaves the drag held");
    assert!(drag::mark(panel.ctx()).is_none(), "the destination rejects artwork carried from before the revert");
    panel.release();
    let layer = |app: &VectorcraftApp| app.session.active().unwrap().doc.layer_of(rect);
    assert_eq!(layer(&panel.app()), Some(source), "the restored rectangle with the same ID has not moved");

    panel.app().run("select.set", json!({"ids": [rect.0]})).unwrap();
    panel.frame();
    panel.drag("Select art of Source", "Destination", Modifiers::NONE);
    assert_eq!(layer(&panel.app()), Some(destination), "a selection-square drag started after the revert still moves the rectangle");
}

/// The target and the selected objects, sorted.
fn targeted(app: &VectorcraftApp) -> (Option<NodeId>, Vec<NodeId>) {
    let st = app.session.active().unwrap();
    let mut ids = st.selection.objects.clone();
    ids.sort();
    (st.selection.target, ids)
}

/// Shift-clicking a target circle selects the art of every row from the last circle clicked to
/// it, as Shift-clicking a name highlights a range of rows (#8639); Shift+Ctrl/Cmd adds a range to
/// the selection. Nothing is targeted, and hidden art in the range is left out.
#[test]
fn shift_clicking_a_target_circle_selects_a_range_of_rows() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, _, [a, b]) = two_rects();
    let rect = |app: &mut VectorcraftApp, x: i32, y: i32| {
        NodeId(app.session.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap())
    };
    let (c, d) = (rect(&mut app, 120, 0), rect(&mut app, 0, 60));
    for (id, name) in [(a, "A"), (b, "B"), (c, "C"), (d, "D")] {
        name_row(&mut app, id, name);
    }
    app.session.execute("select.none", &json!({})).unwrap();
    // Rows top down: the layer, D, C, B, A.
    let mut panel = Panel::new(app, show);
    panel.click_with("Target C", Modifiers::NONE);
    assert_eq!(targeted(&panel.app()), (Some(c), vec![c]));
    panel.click_with("Target A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, b, c]));
    // A Shift range starts at the last circle clicked, not at the end of the last range.
    panel.click_with("Target B", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c]));
    // Shift+Ctrl/Cmd adds a range: from C up to D.
    panel.click_with("Target D", Modifiers::SHIFT | Modifiers::COMMAND);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c, d]));
    // Ctrl/Cmd takes one out again.
    panel.click_with("Target D", Modifiers::COMMAND);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c]));
    // Hidden art in a range stays unselected.
    panel.app().session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    panel.app().session.execute("object.hide", &json!({})).unwrap();
    panel.click_with("Target C", Modifiers::NONE);
    panel.click_with("Target A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, c]));
}

/// The Shift-click anchor of the target circles belongs to the document it was clicked in: node
/// ids are per document, so in another document a Shift-click with no circle clicked there yet
/// targets only its own row, never a range from a row that has the old anchor's id.
#[test]
fn the_target_circle_anchor_does_not_carry_over_to_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    let mut panel = Panel::new(app, show);
    panel.click_with("Target A", egui::Modifiers::NONE);
    let (a2, b2) = {
        let mut app = panel.app();
        let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        let a2 = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        let b2 = NodeId(run(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        name_row(&mut app, a2, "A");
        name_row(&mut app, b2, "B");
        run(&mut app, "select.none", json!({}));
        (a2, b2)
    };
    assert_eq!(a2, a, "the new document reuses the old anchor's id, so a stale anchor would find a row");
    panel.click_with("Target B", egui::Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (Some(b2), vec![b2]));
}

/// Shift-clicking a selection square selects the art of every row from the last square clicked to
/// it, down or up and across a sublayer and a group, leaving out locked and hidden rows, and
/// Shift+Ctrl/Cmd adds that art. A plain click selects one row's art, and Ctrl/Cmd adds it or takes
/// it out again.
#[test]
fn shift_clicking_a_selection_square_selects_the_art_of_a_range_of_rows() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, [_, _, g, b, a, c]) = nested();
    for (id, name) in [(g, "G"), (b, "B"), (a, "A"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    // Rows top down: the layer, the sublayer, G, B (in G), A, then C on the layer itself.
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::NONE);
    assert_eq!(targeted(&panel.app()), (None, vec![a]), "a plain click selects one row's art");
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.len() == 2 && sel.contains(&a) && sel.contains(&c), "a range down, out of the sublayer: {sel:?}");
    // A range starts at the last square clicked, not at the end of the last range.
    panel.click_with("Select art of G", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&a) && !sel.contains(&c), "a range up, across the group: {sel:?}");
    // Shift+Ctrl/Cmd adds a range: from A down to C.
    panel.click_with("Select art of C", Modifiers::SHIFT | Modifiers::COMMAND);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&a) && sel.contains(&c), "{sel:?}");
    // Ctrl/Cmd takes one row's art out again.
    panel.click_with("Select art of C", Modifiers::COMMAND);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && !sel.contains(&c), "{sel:?}");
    // Locked and hidden rows in a range stay unselected.
    panel.app().session.execute("layer.setProps", &json!({"ids": [a.0], "locked": true})).unwrap();
    panel.app().session.execute("layer.setProps", &json!({"ids": [b.0], "visible": false})).unwrap();
    panel.click_with("Select art of G", Modifiers::NONE);
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&c) && !sel.contains(&a) && !sel.contains(&b), "{sel:?}");
}

/// With no selection square clicked yet, Shift-clicking one adds its row's art, or takes it out
/// when it is all selected, and that square becomes where the next Shift-click starts.
#[test]
fn shift_clicking_the_first_selection_square_adds_or_removes_one_row() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, [_, _, g, _, a, c]) = nested();
    for (id, name) in [(g, "G"), (a, "A"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    app.session.execute("select.set", &json!({"ids": [a.0, c.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![c]), "a selected row's art is taken out");
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&a) && sel.contains(&c) && !sel.contains(&g), "the range from A to C: {sel:?}");
}

/// Each document keeps the selection square clicked last in it: after a click in a second
/// document, a Shift-click back in the first selects the range from the first document's square.
#[test]
fn each_document_keeps_its_selection_square_anchor() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, _, [a, b]) = two_rects();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let c = NodeId(run(&mut app, "shape.rectangle", json!({"x": 120, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
    for (id, name) in [(a, "A"), (b, "B"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    run(&mut app, "select.none", json!({}));
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::NONE);
    {
        let mut app = panel.app();
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        let other = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        name_row(&mut app, other, "D");
        run(&mut app, "select.none", json!({}));
    }
    panel.click_with("Select art of D", Modifiers::NONE);
    {
        let mut app = panel.app();
        run(&mut app, "document.activate", json!({"index": 0}));
        run(&mut app, "select.none", json!({}));
    }
    panel.click_with("Select art of C", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, b, c]), "the range from A, the first document's square, to C");
}

/// The rows among `rows` whose selection square is full-sized, then those whose square is the
/// small one, in the order given.
fn squares(app: &VectorcraftApp, rows: &[NodeId]) -> (Vec<NodeId>, Vec<NodeId>) {
    let st = app.session.active().unwrap();
    let tree = DocLayers::new(app, st);
    let (mut full, mut small) = (vec![], vec![]);
    for &id in rows {
        match cells::square_marks(&tree, st.doc.node(id).unwrap()) {
            (true, _) => full.push(id),
            (false, true) => small.push(id),
            (false, false) => {}
        }
    }
    (full, small)
}

/// A layer or sublayer whose selectable art is all selected shows the full-sized square; one
/// holding some of its art, or a group's member instead of the group, shows the small one.
#[test]
fn a_layer_with_all_its_art_selected_shows_the_full_square() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    let rows = [layer, sub, g, b, a, c];
    name_row(&mut app, layer, "Top");
    name_row(&mut app, sub, "Sub");
    name_row(&mut app, a, "A");
    app.session.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(squares(&app, &rows), (vec![a], vec![layer, sub]), "the rectangle's square, small ones on the sublayer and the layer");
    app.session.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(squares(&app, &rows), (vec![b, a], vec![layer, sub, g]), "a group's member is not the group: the sublayer's square stays small");
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of Sub", Modifiers::NONE);
    assert_eq!(squares(&panel.app(), &rows), (vec![sub, g, a], vec![layer]), "the sublayer, its group and rectangle full, the layer small");
    panel.click_with("Select art of Top", Modifiers::NONE);
    assert_eq!(squares(&panel.app(), &rows), (vec![layer, sub, g, a, c], vec![]), "the layer and the sublayer full, with each row's art");
    panel.click_with("Select art of A", Modifiers::COMMAND);
    assert_eq!(squares(&panel.app(), &rows), (vec![g, c], vec![layer, sub]), "one rectangle let go: the layer and the sublayer small again");
    // Locked art cannot be selected, so it does not keep the layer's square small.
    panel.app().session.execute("layer.setProps", &json!({"ids": [c.0], "locked": true})).unwrap();
    panel.click_with("Select art of Sub", Modifiers::NONE);
    assert_eq!(squares(&panel.app(), &rows), (vec![layer, sub, g, a], vec![]), "the layer, the sublayer, the group and the rectangle");
    // Hidden art neither.
    panel.app().session.execute("layer.setProps", &json!({"ids": [c.0], "locked": false, "visible": false})).unwrap();
    panel.app().session.execute("select.set", &json!({"ids": [a.0, g.0]})).unwrap();
    assert_eq!(squares(&panel.app(), &rows), (vec![layer, sub, g, a], vec![]), "hidden art is left out");
    // With nothing targeted, the full layers' target circles show as targeted too.
    let app = panel.app();
    let st = app.session.active().unwrap();
    let tree = DocLayers::new(&app, st);
    assert!(rows::shows_targeted(&tree, st.doc.node(layer).unwrap(), false), "the layer shows as targeted");
}

/// A collapsed row's held-art mark stays legible next to a full selection and inside the hit cell.
#[test]
fn a_collapsed_layers_held_art_mark_is_legible_and_distinct() {
    use crate::tests::panel_harness::Panel;
    use egui::{Color32, Rect, Shape};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 320, "height": 240})).unwrap();
    app.run("layer.new", json!({"name": "Empty", "color": "#20f1da"})).unwrap();
    app.run("layer.new", json!({"name": "Full", "color": "#e33acf"})).unwrap();
    let full = app.run("shape.rectangle", json!({"x": 35, "y": 80, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("layer.new", json!({"name": "Partial", "color": "#e3c33a"})).unwrap();
    let held = app.run("shape.rectangle", json!({"x": 35, "y": 120, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 120, "y": 120, "width": 35, "height": 25})).unwrap();
    app.run("select.set", json!({"ids": [full, held]})).unwrap();
    app.run("ui.layersExpand", json!({"open": false})).unwrap();
    let mut panel = Panel::new(app, show);

    for pixels_per_point in [1.0, 1.5] {
        let (shapes, _) = panel.paint_at(pixels_per_point);
        let cell = |row: &str| panel.rect(&format!("Select art of {row}"));
        let mark = |cell: Rect, fill| {
            shapes.iter().find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == fill && cell.contains(rect.rect.center()) => Some(rect.rect),
                _ => None,
            })
        };
        let held_cell = cell("Partial");
        let full_cell = cell("Full");
        let held = mark(held_cell, Color32::from_rgb(227, 195, 58)).expect("collapsed partial layer's mark");
        let full = mark(full_cell, Color32::from_rgb(227, 58, 207)).expect("full selection mark");
        assert!(held.width() >= 0.75 * full.width(), "the held mark remains easy to see at {pixels_per_point} px/pt");
        assert!(held.width() < full.width(), "full and partial selection remain visibly different");
        assert!(held_cell.contains_rect(held) && full_cell.contains_rect(full));
        assert!(held_cell.width() > full.width() && held_cell.size() == full_cell.size());
        assert!(mark(cell("Empty"), Color32::from_rgb(32, 241, 218)).is_none());
    }
}

/// A layer with no selectable art shows no square, whatever else is selected.
#[test]
fn a_layer_without_art_shows_no_square() {
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    let empty = NodeId(app.session.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    app.session.execute("select.set", &json!({"ids": [c.0, a.0, g.0]})).unwrap();
    let rows = [empty, layer, sub, g, b, a, c];
    assert_eq!(squares(&app, &rows), (vec![layer, sub, g, a, c], vec![]), "the first layer's rows; the new, empty layer's none");
}

/// The panel's set of full layers is the layers and sublayers whose `layer_art(true)` is not empty
/// and all selected, for every selection of the document's objects, hidden and locked ones included.
#[test]
fn full_layers_are_the_layers_with_all_their_art_selected() {
    let (mut app, [_, _, _, _, _, c]) = nested();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    let hidden = id(run(&mut app, "layer.newSublayer", json!({"name": "Hidden"})));
    run(&mut app, "shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20}));
    run(&mut app, "layer.setProps", json!({"ids": [hidden.0], "visible": false}));
    run(&mut app, "layer.setProps", json!({"ids": [c.0], "locked": true}));
    run(&mut app, "layer.new", json!({}));
    let doc = app.session.active().unwrap().doc.clone();
    let (mut layers, mut objects) = (vec![], vec![]);
    for l in &doc.layers {
        l.walk(&mut |n| if n.is_layer() { layers.push(n) } else { objects.push(n.id) });
    }
    assert_eq!((layers.len(), objects.len()), (4, 5), "the layers, the sublayers and the objects");
    for bits in 0u32..(1 << objects.len()) {
        let sel: HashSet<NodeId> = objects.iter().enumerate().filter(|(i, _)| (bits >> i) & 1 == 1).map(|(_, id)| *id).collect();
        let want: HashSet<NodeId> = layers
            .iter()
            .filter(|l| {
                let art = l.layer_art(true);
                !art.is_empty() && art.iter().all(|i| sel.contains(i))
            })
            .map(|l| l.id)
            .collect();
        assert_eq!(rows::full_layers(&doc, &sel), want, "selection {bits:b}");
    }
}

/// A row's menu ends with a Plug-ins submenu while a plug-in lists commands in the Layers panel's
/// context menu (`menu.context`): a submenu named after the plug-in holding those commands, each
/// enabled while its `when` holds for the rows the menu acts on. A pick runs the command on that
/// row's object, whatever the selection, as one undo step.
#[test]
fn row_menus_list_plugin_commands() {
    use craft::keymap::CommandRef;
    use craft::layers::ui::panel::MenuTarget;
    use craft::ui::menu::MenuRow;
    use vectorcraft_plugins::wat::{Given, when_given};
    let (mut app, layer, [a, b]) = two_rects();
    let id = "test.layers.context";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Row Tools","api":2,"version":"1","kind":"filter","commands":[
        {{"id":"one","label":"One","menu":{{"context":[{{"menu":"layers","when":"oneObject"}}]}}}},
        {{"id":"canvas","label":"Canvas","menu":{{"context":[{{"menu":"canvas"}}]}}}}]}}"#
    );
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    let module = wat::parse_str(when_given(&manifest, Given::Input, r#""name":"Target""#, triangle)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    app.run("layer.setProps", json!({"ids": [a.0], "name": "Target"})).unwrap();
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    // The Plug-ins submenu of the menu on `row`: (plug-in, [(label, command, params, enabled)]).
    type Entries = Vec<(String, String, serde_json::Value, bool)>;
    let plugins = |app: &VectorcraftApp, row: NodeId| -> Vec<(String, Entries)> {
        let tree = DocLayers::new(app, app.session.active().unwrap());
        let menu = controls::row_menu(&tree, &MenuTarget::new(Some(layer_key(row))));
        let groups = menu.iter().find_map(|r| match r {
            MenuRow::Submenu(label, groups) if label.as_str() == tl!("Plug-ins") => Some(groups.clone()),
            _ => None,
        });
        let entry = |r: &MenuRow<String>| {
            let MenuRow::Entry(e) = r else { panic!("a plug-in's submenu holds entries only") };
            let c = CommandRef::parse_key(e.value().expect("an entry runs a command")).expect("a command key");
            (e.label().as_str().to_string(), c.id.to_string(), c.params.clone(), e.is_enabled())
        };
        let group = |r: &MenuRow<String>| {
            let MenuRow::Submenu(name, entries) = r else { panic!("a plug-in's group is a submenu") };
            (name.as_str().to_string(), entries.iter().map(entry).collect())
        };
        groups.unwrap_or_default().iter().map(group).collect()
    };
    let one = vectorcraft_engine::cmd::plugin::command_id(id, "one");
    assert_eq!(plugins(&app, a), vec![("Row Tools".to_string(), vec![("One".to_string(), one.clone(), json!({"ids": [a.0]}), true)])]);
    assert!(!plugins(&app, layer)[0].1[0].3, "a layer row is not one object");

    let undo = undo_len(&app);
    feed(&mut app, vec![LayersEvent::menu(MenuTarget::new(Some(layer_key(a))), CommandRef::with_params(&one, json!({"ids": [a.0]})).key())]);
    let st = app.session.active().unwrap();
    assert_eq!((undo_len(&app), st.history.undo.last().map(|s| s.label.as_str())), (undo + 1, Some("One")));
    assert!(st.doc.node(a).is_none() && st.doc.node(b).is_some(), "the plug-in was given the row's object, not the selection");

    app.run("plugin.remove", json!({"id": id})).unwrap();
    assert!(plugins(&app, b).is_empty(), "removed: no Plug-ins submenu");
}

/// Layer `id`'s color in the active document.
fn layer_color_of(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::LayerColor {
    match app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Layer { color, .. } => color,
        _ => panic!("{id} is not a layer"),
    }
}

/// The preset of `LAYER_COLORS` named `name`.
fn preset(name: &str) -> vectorcraft_doc::LayerColor {
    let i = vectorcraft_doc::LAYER_COLORS.iter().position(|(n, _)| *n == name).unwrap();
    vectorcraft_doc::LayerColor::Preset(u8::try_from(i).unwrap())
}

/// Right-clicks the row named `row`, opening its menu.
fn row_menu_on(panel: &mut crate::tests::panel_harness::Panel, row: &str) {
    panel.secondary_click_role(row, craft::ui::contract::Role::TREE_ITEM);
}

/// Right-clicks the row named `row` and picks `color` in its Label Color submenu.
fn pick_label_color(panel: &mut crate::tests::panel_harness::Panel, row: &str, color: &str) {
    row_menu_on(panel, row);
    panel.click_menu_item("Label Color");
    panel.click_role(color, craft::ui::contract::Role::MENU_ITEM_CHECK_BOX);
}

/// A layer row's Label Color submenu sets the layer's color: the label's layer color, in one undo step, shown by
/// the row's color bar and checked in the submenu (the row's label), and the canvas draws that layer's selection
/// in it. No Color sets the layer back to Light Blue. With two layer rows highlighted, one pick colors both in one
/// step. An object row's menu has no Label Color submenu.
#[test]
fn label_color_sets_the_layer_color() {
    use crate::tests::panel_harness::Panel;
    use craft::theme::LabelColor;

    let (mut app, layer, [a, _]) = two_rects();
    name_row(&mut app, layer, "Art");
    name_row(&mut app, a, "A");
    app.run("layer.new", json!({})).unwrap();
    let other = app.session.active().unwrap().current_layer().unwrap();
    name_row(&mut app, other, "Other");
    expand(&mut app, &json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let info = |panel: &Panel, id: NodeId| {
        let app = panel.app();
        DocLayers::new(&app, app.session.active().unwrap()).info(&RowId::Node(id))
    };

    let mut panel = Panel::new(app, show);
    let undo = undo_len(&panel.app());
    pick_label_color(&mut panel, "Art", "Green");
    assert_eq!(layer_color_of(&panel.app(), layer), preset("Green"));
    assert_eq!(undo_len(&panel.app()), undo + 1, "one undo step");
    let [r, g, b] = preset("Green").rgb();
    let row = info(&panel, layer);
    assert_eq!(row.color, Some(craft::ui::style::DataColor::new(Color32::from_rgb(r, g, b))), "the row's color bar");
    assert_eq!(row.label, Some(LabelColor::Green), "the submenu checks Green");
    panel.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().doc.layer_color(a), [r, g, b], "the selection is drawn in Green");
    panel.app().run("select.none", json!({})).unwrap();

    pick_label_color(&mut panel, "Art", "No Color");
    assert_eq!(layer_color_of(&panel.app(), layer), preset("Light Blue"));
    assert_eq!(info(&panel, layer).label, None);

    panel.app().run("layer.highlight", json!({"ids": [layer.0, other.0], "mode": "set"})).unwrap();
    let undo = undo_len(&panel.app());
    pick_label_color(&mut panel, "Other", "Red");
    assert_eq!(layer_color_of(&panel.app(), layer), preset("Red"));
    assert_eq!(layer_color_of(&panel.app(), other), preset("Red"));
    assert_eq!(undo_len(&panel.app()), undo + 1, "both layers in one undo step");

    panel.app().run("layer.highlight", json!({"ids": [], "mode": "set"})).unwrap();
    row_menu_on(&mut panel, "A");
    assert!(panel.shows("Layer Options…") || panel.shows("Options…"), "the object row's menu is open");
    assert!(!panel.shows("Label Color"), "an object has no layer color of its own");
}

/// A label color pick (the row menu's submenu or the eye's menu) colors the layer and sublayer rows among its rows in
/// one `layer.setProps`, leaving objects and ruler guides out; with no layer among them there is no command.
#[test]
fn label_color_picks_color_only_layer_rows() {
    use craft::theme::LabelColor;

    let (mut app, layer, [a, _]) = two_rects();
    let sub = NodeId(app.run("layer.newSublayer", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let command = |rows: &[RowId], color| rows::label_color_command(&doc, rows, color);
    let rows = [RowId::Node(a), RowId::Node(layer), RowId::Guide(0), RowId::Node(sub)];
    assert_eq!(command(&rows, Some(LabelColor::Seafoam)), Some(("layer.setProps".into(), json!({"ids": [layer.0, sub.0], "color": "Teal"}))));
    assert_eq!(command(&[RowId::Node(sub)], None), Some(("layer.setProps".into(), json!({"ids": [sub.0], "color": "Light Blue"}))));
    assert_eq!(command(&[RowId::Node(a), RowId::Guide(0)], Some(LabelColor::Green)), None, "no layer row");
}

/// Locate Object in an object row's menu finds the art selected on the canvas, whichever row was right-clicked, and is
/// off with nothing selected. A ruler guide row's entry finds the selected art as well.
#[test]
fn row_menu_locate_object_finds_the_canvas_selection() {
    use crate::tests::panel_harness::Panel;
    use craft::keymap::CommandRef;
    use craft::layers::ui::panel::MenuTarget;
    use craft::ui::menu::MenuRow;

    let (mut app, layer, [a, b]) = two_rects();
    name_row(&mut app, layer, "Art");
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();

    let mut panel = Panel::new(app, show);
    row_menu_on(&mut panel, "B");
    assert!(panel.menu_item_enabled("Locate Object"));
    panel.click_menu_item("Locate Object");
    assert_eq!(rows_of(&panel.app()), vec![a], "the selected object's row, not the right-clicked one");

    panel.app().run("select.none", json!({})).unwrap();
    row_menu_on(&mut panel, "B");
    assert!(!panel.menu_item_enabled("Locate Object"), "nothing selected to locate");

    // A ruler guide row's entry finds the canvas selection too, not the guide.
    panel.app().run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    panel.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    let (command, params, enabled) = {
        let app = panel.app();
        let tree = DocLayers::new(&app, app.session.active().unwrap());
        let menu = controls::row_menu(&tree, &MenuTarget::new(Some(LayerRowKey::Layer(RowId::Guide(0)))));
        menu.iter()
            .find_map(|r| match r {
                MenuRow::Entry(e) if e.label().as_str() == "Locate Object" => {
                    let c = CommandRef::parse_key(e.value().expect("a command")).expect("a command key");
                    Some((c.id.to_string(), c.params.clone(), e.is_enabled()))
                }
                _ => None,
            })
            .expect("a guide row's menu has Locate Object")
    };
    assert!(enabled, "art is selected");
    panel.app().run(&command, params).unwrap();
    assert_eq!(rows_of(&panel.app()), vec![b], "the selected object's row, not the guide's");
}

/// Collect in New Layer in an object row's menu moves the row, or every highlighted row when it is one of them, into
/// a new sublayer in one undo step, whatever art is selected. The new layer's row is highlighted.
#[test]
fn row_menu_collects_its_rows_in_a_new_layer() {
    use crate::tests::panel_harness::Panel;

    let (mut app, layer, [a, b]) = two_rects();
    let c = NodeId(app.run("shape.rectangle", json!({"x": 120, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    for (id, name) in [(layer, "Art"), (a, "A"), (b, "B"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("layer.highlight", json!({"ids": [a.0, b.0]})).unwrap();
    let held = |app: &VectorcraftApp, id: NodeId| -> Vec<NodeId> {
        app.session.active().unwrap().doc.node(id).unwrap().children().unwrap().iter().map(|n| n.id).collect()
    };

    let mut panel = Panel::new(app, show);
    let undo = undo_len(&panel.app());
    row_menu_on(&mut panel, "C");
    panel.click_menu_item("Collect in New Layer");
    let [alone] = rows_of(&panel.app())[..] else { panic!("the new layer's row alone is highlighted") };
    assert_eq!(held(&panel.app(), alone), vec![c], "a row that is not highlighted is collected alone");
    assert_eq!(held(&panel.app(), layer), vec![a, b, alone], "the new layer is where the row was");
    assert_eq!(undo_len(&panel.app()), undo + 1, "one undo step");

    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("layer.highlight", json!({"ids": [a.0, b.0]})).unwrap();
    row_menu_on(&mut panel, "B");
    panel.click_menu_item("Collect in New Layer");
    let [both] = rows_of(&panel.app())[..] else { panic!("the new layer's row alone is highlighted") };
    assert_eq!(held(&panel.app(), both), vec![a, b], "every highlighted row is collected");
    assert_eq!(held(&panel.app(), layer), vec![both, c]);
}

/// Collect in New Layer in the row menu of `row`: its parameters and whether it is on. `None` when the menu has no
/// such entry.
fn row_menu_collect(app: &VectorcraftApp, row: RowId) -> Option<(serde_json::Value, bool)> {
    use craft::keymap::CommandRef;
    use craft::layers::ui::panel::MenuTarget;
    use craft::ui::menu::MenuRow;

    let tree = DocLayers::new(app, app.session.active().unwrap());
    controls::row_menu(&tree, &MenuTarget::new(Some(LayerRowKey::Layer(row)))).iter().find_map(|r| {
        let MenuRow::Entry(e) = r else { return None };
        let c = CommandRef::parse_key(e.value()?)?;
        (c.id == "layer.collectInNew").then(|| (c.params.clone(), e.is_enabled()))
    })
}

/// Collect in New Layer in the panel menu: its parameters and whether it is on.
fn panel_menu_collect(app: &VectorcraftApp) -> (serde_json::Value, bool) {
    use craft::ui::menu::PanelRow;
    use craft::ui::runtime::commands::{CommandState, CommandStates};

    let mut states = CommandStates::default();
    controls::menu_states(app, &mut states);
    let command = controls::menu_rows(app).into_iter().find_map(|r| match r {
        PanelRow::Command(c) if c.id == "layer.collectInNew" => Some(c),
        _ => None,
    });
    let command = command.expect("the panel menu has the command");
    (command.params.clone(), states.get(&command).is_some_and(CommandState::is_enabled))
}

/// Whether Collect in New Layer in the panel menu is on.
fn panel_menu_collects(app: &VectorcraftApp) -> bool {
    panel_menu_collect(app).1
}

/// Whether each entry of the panel menu whose command starts with `prefix` is on, in menu order.
fn panel_menu_on(app: &VectorcraftApp, prefix: &str) -> Vec<bool> {
    use craft::ui::menu::PanelRow;
    use craft::ui::runtime::commands::{CommandState, CommandStates};

    let mut states = CommandStates::default();
    controls::menu_states(app, &mut states);
    let commands = controls::menu_rows(app).into_iter().filter_map(|r| match r {
        PanelRow::Command(c) if c.id.starts_with(prefix) => Some(c),
        _ => None,
    });
    commands.map(|c| states.get(&c).is_some_and(CommandState::is_enabled)).collect()
}

/// Both Release to Layers entries are on for layers and groups with objects to release. They are off for
/// individual objects, empty layers, a group that serves as a clipping path, and a layer holding only its clipping path.
/// Merge Selected is on for a row and another layer, and off when the row is that clipping path or in it, or no layer is
/// highlighted. Collect in New Layer is off for that clipping path and the art in it.
/// Reverse Order is on for two objects of one layer, and off when they are in different layers or one is that clipping path.
#[test]
fn release_merge_and_reverse_are_off_for_a_group_that_clips() {
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    let highlight = |app: &mut VectorcraftApp, rows: &[NodeId]| {
        let ids: Vec<u64> = rows.iter().map(|r| r.0).collect();
        app.session.execute("layer.highlight", &json!({ "ids": ids })).unwrap();
    };
    for (row, on) in [(layer, true), (sub, true), (g, true), (a, false)] {
        highlight(&mut app, &[row]);
        assert_eq!(panel_menu_on(&app, "layer.releaseToLayers"), [on, on], "{row:?}");
    }
    let top = NodeId(app.session.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    highlight(&mut app, &[top]);
    assert_eq!(panel_menu_on(&app, "layer.releaseToLayers"), [false, false]);
    for (rows, on) in [([g, top], true), ([a, top], true), ([a, g], false)] {
        highlight(&mut app, &rows);
        assert_eq!(panel_menu_on(&app, "layer.merge"), [on], "{rows:?}");
    }
    for (rows, on) in [([a, g], true), ([a, c], false)] {
        highlight(&mut app, &rows);
        assert_eq!(panel_menu_on(&app, "layer.reverse"), [on], "{rows:?}");
    }
    // With the group below the other object, the sublayer clips by it.
    app.session
        .edit("t", |d, _| {
            d.move_node(g, Some(sub), 0)?;
            d.node_mut(sub).unwrap().set_clips(true);
            Ok(())
        })
        .unwrap();
    for (row, on) in [(g, false), (sub, true), (b, false)] {
        highlight(&mut app, &[row]);
        assert_eq!(panel_menu_on(&app, "layer.releaseToLayers"), [on, on], "{row:?}");
    }
    for (rows, on) in [([g, top], false), ([b, top], false), ([a, top], true)] {
        highlight(&mut app, &rows);
        assert_eq!(panel_menu_on(&app, "layer.merge"), [on], "{rows:?}");
    }
    for (row, on) in [(g, false), (b, false), (a, true)] {
        highlight(&mut app, &[row]);
        assert_eq!(panel_menu_on(&app, "layer.collectInNew"), [on], "{row:?}");
    }
    highlight(&mut app, &[a, g]);
    assert_eq!(panel_menu_on(&app, "layer.reverse"), [false]);

    app.session
        .edit("t", |d, _| {
            d.remove(a)?;
            Ok(())
        })
        .unwrap();
    highlight(&mut app, &[sub]);
    assert_eq!(panel_menu_on(&app, "layer.releaseToLayers"), [false, false]);
}

/// Collect in New Layer is on for layers, sublayers, groups and objects, locked and hidden ones included. In isolation
/// mode it is off, in the row menu and the panel menu, when the new layer would go outside the isolated art, where the
/// panel does not list it. A ruler guide's row does not have it, and a guide highlighted with a row is left out.
#[test]
fn collect_in_new_layer_is_off_when_the_new_layer_is_not_listed() {
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    let on = |app: &VectorcraftApp, id: NodeId| row_menu_collect(app, RowId::Node(id)).unwrap().1;
    app.run("layer.setProps", json!({"ids": [a.0], "locked": true})).unwrap();
    app.run("layer.setProps", json!({"ids": [g.0], "visible": false})).unwrap();
    assert_eq!([layer, sub, g, b, a].map(|id| on(&app, id)), [true; 5]);

    // The new layer goes in the isolated sublayer for what the sublayer holds, and beside it for its own row.
    app.run("layer.setProps", json!({"ids": [g.0], "visible": true})).unwrap();
    app.run("object.isolate", json!({"id": sub.0})).unwrap();
    assert_eq!([sub, g, b, a].map(|id| on(&app, id)), [false, true, true, true]);
    for (row, want) in [(sub, false), (b, true)] {
        app.run("layer.highlight", json!({"ids": [row.0]})).unwrap();
        assert_eq!(panel_menu_collects(&app), want, "the panel menu follows the same rule");
    }
    // A row left highlighted outside the sublayer is not collected with the rows the panel lists, nor in their place.
    app.session.active_mut().unwrap().layer_rows = vec![c, b];
    let only_b = (json!({"ids": [b.0]}), true);
    assert_eq!((row_menu_collect(&app, RowId::Node(b)), panel_menu_collect(&app)), (Some(only_b.clone()), only_b));
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    app.session.active_mut().unwrap().layer_rows = vec![c];
    assert!(!panel_menu_collects(&app));
    // No layer goes in a group, so the new one would go outside the isolated group.
    app.run("object.isolate", json!({"id": g.0})).unwrap();
    app.run("layer.highlight", json!({"ids": [b.0]})).unwrap();
    assert!(!on(&app, b) && !panel_menu_collects(&app));
    app.run("layer.highlight", json!({"ids": []})).unwrap();
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    assert!(!panel_menu_collects(&app), "nor for the selected art");
    app.run("object.exitIsolation", json!({"all": true})).unwrap();
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    assert!(panel_menu_collects(&app), "the selected art, with no row highlighted");

    app.run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    assert_eq!(row_menu_collect(&app, RowId::Guide(0)), None);
    let guide = app.session.active().unwrap().doc.ruler_guides()[0].id.unwrap();
    // `layer.highlight` refuses the id of a ruler guide, so the test sets the highlighted rows itself.
    app.session.active_mut().unwrap().layer_rows = vec![guide, a];
    assert_eq!(row_menu_collect(&app, RowId::Node(a)), Some((json!({"ids": [a.0]}), true)));
}

/// While an opacity mask is edited, Collect in New Layer is off for its art, as New Layer is refused there.
#[test]
fn collect_in_new_layer_is_off_while_an_opacity_mask_is_edited() {
    let (mut app, _, [a, b]) = two_rects();
    app.run("transparency.makeOpacityMask", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("transparency.editOpacityMask", json!({})).unwrap();
    let st = app.session.active().unwrap();
    let mask = st.doc.mask_edit.expect("editing the mask").layer;
    let art = st.doc.node(mask).unwrap().children().unwrap()[0].id;
    app.run("layer.highlight", json!({"ids": [art.0]})).unwrap();
    assert!(!row_menu_collect(&app, RowId::Node(art)).unwrap().1);
    assert!(!panel_menu_collects(&app));
}

/// From the top-layer row menu, Locate Object scrolls the selected artwork's offscreen row into view.
#[test]
fn layer_row_menu_locate_object_scrolls_to_the_selected_artwork() {
    use crate::tests::panel_harness::Panel;

    let (mut app, layer, [bottom, _]) = two_rects();
    name_row(&mut app, layer, "Art");
    name_row(&mut app, bottom, "Located artwork");
    for i in 0..30 {
        app.run("shape.rectangle", json!({"x": i * 3, "y": 80, "width": 10, "height": 10})).unwrap();
    }
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [bottom.0]})).unwrap();

    let mut panel = Panel::new(app, show);
    panel.exact_window(egui::vec2(360.0, 240.0));
    panel.frame();
    assert!(!panel.shows("Located artwork") || !panel.in_view("Located artwork"), "the selected object's row starts offscreen");
    row_menu_on(&mut panel, "Art");
    assert!(panel.menu_item_enabled("Locate Object"));
    panel.click_menu_item("Locate Object");
    for _ in 0..4 {
        panel.frame();
    }
    assert_eq!(rows_of(&panel.app()), vec![bottom]);
    assert!(panel.in_view("Located artwork"), "Locate Object scrolls the selected artwork into view");
}

/// Collect for Export in a row's menu makes an asset of that row's art, not the canvas selection, and shows the
/// Asset Export panel with it selected. Picking it again adds no asset and no undo step and still shows it. An empty
/// layer's entries are off; a layer holding only a path made into a guide has art to collect.
#[test]
fn row_menu_collect_for_export_shows_the_new_asset() {
    use crate::tests::panel_harness::Panel;
    use craft::keymap::CommandRef;

    let (mut app, layer, [a, b]) = two_rects();
    name_row(&mut app, layer, "Art");
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let assets = |panel: &Panel| panel.app().session.active().unwrap().doc.assets.iter().map(|x| (x.id, x.nodes.clone())).collect::<Vec<_>>();
    let shown = |panel: &Panel| crate::panel_docking::visible(&panel.app(), crate::panels::asset_export::ID);

    let mut panel = Panel::new(app, show);
    assert!(!shown(&panel));
    let undo = undo_len(&panel.app());
    row_menu_on(&mut panel, "B");
    panel.click_menu_item("Collect for Export");
    panel.click_menu_item("As Single Asset");
    let made = assets(&panel);
    assert_eq!(made.iter().map(|(_, nodes)| nodes.clone()).collect::<Vec<_>>(), vec![vec![b]], "the row's art");
    assert_eq!(undo_len(&panel.app()), undo + 1);
    assert!(shown(&panel), "Asset Export shows the new asset");
    assert_eq!(crate::panels::asset_export::selected(&panel.app()), vec![made[0].0], "selected in the panel");

    crate::panel_docking::hide_group(&mut panel.app(), crate::panels::asset_export::ID).unwrap();
    assert!(!shown(&panel));
    row_menu_on(&mut panel, "B");
    panel.click_menu_item("Collect for Export");
    panel.click_menu_item("As Single Asset");
    assert_eq!(assets(&panel), made, "no second asset");
    assert_eq!(undo_len(&panel.app()), undo + 1, "no undo step");
    assert!(shown(&panel));

    let empty = NodeId(panel.app().run("layer.new", json!({"name": "Empty"})).unwrap()["id"].as_u64().unwrap());
    let collect_entries = |row: NodeId| {
        let app = panel.app();
        let tree = DocLayers::new(&app, app.session.active().unwrap());
        let menu = controls::row_menu(&tree, &craft::layers::ui::panel::MenuTarget::new(Some(layer_key(row))));
        let entries = menu.iter().find_map(|r| match r {
            craft::ui::menu::MenuRow::Submenu(label, entries) if label.as_str() == tl!("Collect for Export") => Some(entries.clone()),
            _ => None,
        });
        let entry = |r: &craft::ui::menu::MenuRow<String>| {
            let craft::ui::menu::MenuRow::Entry(e) = r else { panic!("a Collect for Export submenu holds entries only") };
            let c = CommandRef::parse_key(e.value().expect("an entry runs a command")).expect("a command key");
            (c.id.to_string(), c.params.clone(), e.is_enabled())
        };
        entries.expect("a Collect for Export submenu").iter().map(entry).collect::<Vec<_>>()
    };
    let collect_enabled = |row| collect_entries(row).iter().map(|e| e.2).collect::<Vec<_>>();
    assert_eq!(collect_enabled(empty), [false, false], "an empty layer has no art");
    assert_eq!(collect_enabled(layer), [true, true]);
    let guides = NodeId(panel.app().run("layer.new", json!({"name": "Guides"})).unwrap()["id"].as_u64().unwrap());
    panel.app().run("shape.rectangle", json!({"x": 0, "y": 100, "width": 20, "height": 20})).unwrap();
    panel.app().run("view.guides.make", json!({})).unwrap();
    assert_eq!(collect_enabled(guides), [true, true], "assets.add collects a path made into a guide");

    panel.app().run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    let guide = panel.app().session.active().unwrap().doc.ruler_guides()[0].id.unwrap();
    // A ruler guide among the highlighted rows (`layer.locate {id}` of a guide highlights its node).
    panel.app().session.active_mut().unwrap().layer_rows = vec![layer, guide];
    let entries = collect_entries(layer);
    assert_eq!(entries.iter().map(|e| e.2).collect::<Vec<_>>(), [true, true], "highlighted ruler guides do not block collecting art");
    for (_, params, _) in &entries {
        assert_eq!(params["ids"], json!([layer.0]), "highlighted ruler guides are left out");
    }
    let (command, params, _) = &entries[0];
    panel.app().run(command, params.clone()).unwrap();

    // The panel menu's entries follow the same rule for the highlighted rows.
    let panel_entry = |panel: &Panel, ids: &[NodeId]| {
        let mut states = craft::ui::runtime::commands::CommandStates::default();
        controls::menu_states(&panel.app(), &mut states);
        let row = CommandRef::with_params("ui.collectForExport", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "multiple": false}));
        states.get(&row).map(craft::ui::runtime::commands::CommandState::is_enabled)
    };
    panel.app().session.active_mut().unwrap().layer_rows = vec![empty];
    assert_eq!(panel_entry(&panel, &[empty]), Some(false), "an empty layer has no art");
    panel.app().session.active_mut().unwrap().layer_rows = vec![layer, guide];
    assert_eq!(panel_entry(&panel, &[layer]), Some(true), "the guide is left out");

    panel.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    panel.app().session.active_mut().unwrap().layer_rows = vec![guide];
    assert_eq!(panel_entry(&panel, &[]), Some(false), "a ruler guide alone does not fall back to selected art");
    panel.app().session.active_mut().unwrap().layer_rows = vec![layer, guide];

    // A refused call leaves the assets, the undo history and the panel as they were.
    crate::panel_docking::hide_group(&mut panel.app(), crate::panels::asset_export::ID).unwrap();
    panel.app().run("select.none", json!({})).unwrap();
    let (before, undo) = (assets(&panel), undo_len(&panel.app()));
    assert!(panel.app().run("ui.collectForExport", json!({"multiple": "yes"})).is_err(), "multiple must be true or false");
    assert!(panel.app().run("ui.collectForExport", json!({})).is_err(), "nothing selected to collect");
    assert_eq!((assets(&panel), undo_len(&panel.app())), (before, undo));
    assert!(!shown(&panel));
}

/// Whether `a` and `b` are within float rounding of each other.
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

/// Object `id`'s opacity in the active document.
fn opacity(app: &VectorcraftApp, id: NodeId) -> f32 {
    app.session.active().unwrap().doc.node(id).unwrap().opacity
}

/// Two documents, each with rows "A" and "B" of the same local IDs in both; A has a second fill and 30% opacity.
/// The first document is active.
fn two_documents_with_a_styled() -> (VectorcraftApp, [NodeId; 2]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut ids = Vec::new();
    for _ in 0..2 {
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut add = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let (a, b) = (add(0), add(60));
        name_row(&mut app, a, "A");
        name_row(&mut app, b, "B");
        app.run("appearance.addFill", json!({"ids": [a.0]})).unwrap();
        app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
        app.run("select.none", json!({})).unwrap();
        ids.push([a, b]);
    }
    assert_eq!(ids[0], ids[1], "the documents have different objects with the same local IDs");
    assert!(app.session.set_active(0));
    (app, ids[0])
}

/// The Layers panel under three list rows that drag, from the active document, a paint, the bottom object as
/// selected art and the bottom object's appearance.
fn drag_sources_and_layers(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::panel_drag::PanelDrag;
    use craft::ui::contract::ListDrag;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::list::{List, ListRow};

    let st = app.session.active().unwrap();
    let (document, reverts) = (st.uid, st.reverts);
    let source = st.doc.layers[0].children().unwrap()[0].id;
    let drags = [
        ("Dragged paint", PanelDrag::paint(vectorcraft_color::Paint::None)),
        ("Dragged art", PanelDrag::Art { document, reverts, ids: vec![source] }),
        ("Dragged appearance", PanelDrag::Appearance { document, reverts, source }),
    ];
    egui::Panel::top("drag-sources").exact_size(150.0).show(ui, |ui| {
        for (name, drag) in drags {
            ui.allocate_ui(egui::vec2(ui.available_width(), 48.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new(name)
                    .drag_payload(move |_: &ListDrag<usize>| Some(drag.clone()))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new(name));
            });
        }
    });
    show(app, ui);
}

/// A target circle takes an appearance from another row's circle of the same document: a plain drop moves it and an
/// Alt drop copies it. Held back over its own row's circle, the appearance is refused and nothing changes.
#[test]
fn a_target_circle_takes_another_rows_appearance_and_refuses_its_own() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Event, Modifiers};

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, show);

    let own = panel.rect_role("Target A", Role::BUTTON).center();
    let other = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, other - own);
    assert!(drag::mark(panel.ctx()).is_some(), "another row's circle takes the appearance");
    panel.frame_with(vec![Event::PointerMoved(own)]);
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses its own row's appearance");
    let history = undo_len(&panel.app());
    panel.release();
    {
        let app = panel.app();
        assert_eq!(undo_len(&app), history, "the drop on its own circle makes no edit");
        assert!(near(opacity(&app, a), 0.3) && near(opacity(&app, b), 1.0));
    }

    panel.drag("Target A", "Target B", Modifiers::ALT);
    {
        let app = panel.app();
        assert!(near(opacity(&app, a), 0.3) && near(opacity(&app, b), 0.3), "an Alt drop copies the appearance");
    }
    panel.app().run("transparency.set", json!({"ids": [a.0], "opacity": 50})).unwrap();
    panel.drag("Target A", "Target B", Modifiers::NONE);
    let app = panel.app();
    assert!(near(opacity(&app, a), 1.0) && near(opacity(&app, b), 0.5), "a plain drop moves the appearance");
}

/// A target circle refuses an appearance carried over from another document: held across Next Document and
/// released on the new document's circle, it leaves the objects with the same IDs there as they were.
#[test]
fn a_target_circle_refuses_an_appearance_from_another_document() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Event, Key, Modifiers};

    let (app, [a, b]) = two_documents_with_a_styled();
    let first = app.session.active().unwrap().uid;
    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the circle takes an appearance from its own document");

    panel.key(Key::F6, Modifiers::COMMAND);
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_ne!(st.uid, first, "Next Document switches documents during the drag");
        st.history.undo.len()
    };
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.frame_with(vec![Event::PointerMoved(to)]);
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { document, source, .. }) if *document == first && *source == a));
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses an appearance from another document");
    panel.release();
    {
        let app = panel.app();
        assert!(near(opacity(&app, b), 1.0), "the object with the same ID keeps its look");
        assert_eq!(undo_len(&app), history, "the foreign drop makes no edit");
    }

    panel.drag("Target A", "Target B", Modifiers::NONE);
    assert!(near(opacity(&panel.app(), b), 0.3), "a drag within the new document still moves the appearance");
}

/// A target circle takes only an appearance: a paint or the selected art dragged from a panel is refused and
/// leaves the row as it was.
#[test]
fn a_target_circle_refuses_a_paint_and_dragged_art() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, drag_sources_and_layers);
    let hold = |panel: &mut Panel, name: &str| {
        let from = panel.rect_role(name, Role::LIST_ITEM).center();
        let to = panel.rect_role("Target B", Role::BUTTON).center();
        panel.drag_hold_role(name, Role::LIST_ITEM, to - from);
        drag::active::<PanelDrag>(panel.ctx()).map(|carried| (*carried).clone())
    };

    for name in ["Dragged paint", "Dragged art"] {
        let carried = hold(&mut panel, name);
        assert!(matches!(carried, Some(PanelDrag::Paint { .. } | PanelDrag::Art { .. })), "{name} carries its payload");
        assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses {name}");
        let history = undo_len(&panel.app());
        panel.release();
        let app = panel.app();
        assert_eq!(undo_len(&app), history, "{name} makes no edit");
        assert!(near(opacity(&app, b), 1.0), "{name} leaves the row's appearance alone");
    }

    let carried = hold(&mut panel, "Dragged appearance");
    let (document, reverts) = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    assert_eq!(carried, Some(PanelDrag::Appearance { document, reverts, source: a }));
    assert!(drag::mark(panel.ctx()).is_some(), "the circle takes an appearance from a panel");
    panel.release();
    assert!(near(opacity(&panel.app(), b), 0.3), "the dropped appearance moves to the row");
}

/// A target circle's appearance held across File › Revert and dropped on another row's circle
/// leaves the restored objects with the same IDs as they were; a drag started after the revert
/// still moves the appearance.
#[test]
fn a_target_circle_drop_after_file_revert_leaves_the_restored_appearance_in_place() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::Modifiers;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [a.0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff", "ids": [b.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let folder = vectorcraft_testkit::TempDir::new("layers-appearance-drag-revert");
    let path = folder.join("drawing.vectorcraft");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    let fill = |app: &VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    let (red, blue) = (fill(&app, a), fill(&app, b));
    assert_ne!(red, blue);
    // An edit that leaves the rows where they are, so the revert has changes to discard.
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [b.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();

    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the other row's circle takes the appearance before the revert");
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
        st.history.undo.len()
    };
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { source, .. }) if *source == a), "the revert leaves the drag held");
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses an appearance carried from before the revert");
    panel.release();
    {
        let app = panel.app();
        assert_eq!((fill(&app, a), fill(&app, b)), (red.clone(), blue.clone()), "the restored objects with the same IDs keep their looks");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history, "the stale drop makes no edit");
    }

    panel.drag("Target A", "Target B", Modifiers::NONE);
    assert_eq!(fill(&panel.app(), b), red, "a target circle drag started after the revert still moves the appearance");
}

/// The cardinal four-point outline actually painted by the native cell, independently of its constants.
fn appearance_diamond(shape: &egui::Shape) -> Option<(egui::Pos2, f32, f32)> {
    let egui::Shape::Path(path) = shape else { return None };
    if !path.closed || path.fill != egui::Color32::TRANSPARENT || path.points.len() != 4 {
        return None;
    }
    let c = egui::pos2((path.points[0].x + path.points[2].x) / 2.0, (path.points[0].y + path.points[2].y) / 2.0);
    let r = path.points[0].distance(c);
    if ![2.5, 1.0].iter().any(|expected| (r - expected).abs() < 1e-4) {
        return None;
    }
    let expected = [c - egui::vec2(0.0, r), c + egui::vec2(r, 0.0), c + egui::vec2(0.0, r), c - egui::vec2(r, 0.0)];
    path.points.iter().zip(expected).all(|(a, b)| a.distance(b) < 1e-4).then_some((c, r, path.stroke.width))
}

/// The actual native cell's marks at `name`, read from the fixture's paint output: radius, diamond, width.
fn target_marks_painted(panel: &mut crate::tests::panel_harness::Panel, name: &str) -> Vec<(f32, bool, f32)> {
    let center = panel.rect(name).center();
    let (shapes, _) = panel.paint_at(1.0);
    let ink = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Circle(circle) if circle.center.distance(center) < 0.01 && (circle.radius - 5.0).abs() < 1e-4 => Some(circle.stroke.color),
            _ => None,
        })
        .expect("the cell's outer target ring");
    for shape in &shapes {
        if appearance_diamond(shape).is_some_and(|(at, _, _)| at.distance(center) < 0.01)
            && let egui::Shape::Path(path) = shape
        {
            assert_eq!(path.stroke.color, egui::epaint::ColorMode::Solid(ink), "the native marker keeps the target ring's themed ink");
            assert_eq!(path.stroke.kind, egui::StrokeKind::Middle, "the diamond's stroke is centered on its outline");
        }
    }
    let mut marks: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Circle(circle)
                if circle.center.distance(center) < 0.01 && circle.radius < 5.0 && circle.fill == egui::Color32::TRANSPARENT =>
            {
                Some((circle.radius, false, circle.stroke.width))
            }
            shape => appearance_diamond(shape).filter(|(at, _, _)| at.distance(center) < 0.01).map(|(_, r, width)| (r, true, width)),
        })
        .collect();
    marks.sort_by(|a, b| a.0.total_cmp(&b.0));
    marks
}

/// Retain #8757's historical regression name: the own-appearance diamond leaves the actual inner
/// ring visible, and neither, targeted, styled and both paint four different looks.
#[test]
fn a_targeted_circle_with_an_appearance_shows_both_ring_and_dot() {
    use crate::tests::panel_harness::Panel;
    let (mut app, _, [a, _]) = two_rects();
    name_row(&mut app, a, "A");
    let mut panel = Panel::new(app, show);
    let neither = target_marks_painted(&mut panel, "Target A");
    panel.click("Target A");
    let targeted = target_marks_painted(&mut panel, "Target A");
    panel.app().session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    panel.frame();
    let both = target_marks_painted(&mut panel, "Target A");
    panel.app().session.execute("select.none", &json!({})).unwrap();
    panel.frame();
    let styled = target_marks_painted(&mut panel, "Target A");
    let ring = both.iter().find(|m| (m.0 - 2.8).abs() < 1e-4 && !m.1).expect("the actual inner ring");
    let mark = both.iter().find(|m| m.1).expect("the actual hollow diamond");
    let outer_extent = mark.0 + mark.2 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(outer_extent < ring.0 - ring.2 / 2.0 - 0.5, "the diamond {mark:?} covers the ring {ring:?}");
    assert!((mark.0 - 1.0).abs() < 1e-4);
    assert_eq!(mark.2, ring.2, "the marker retains the theme's thin stroke");
    let alone = styled.iter().find(|m| m.1).expect("the standalone diamond");
    assert!((alone.0 - 2.5).abs() < 1e-4);
    let looks = [&neither, &targeted, &styled, &both];
    for (i, x) in looks.iter().enumerate() {
        for y in &looks[i + 1..] {
            assert_ne!(x, y, "all four actual cell looks differ");
        }
    }
}

/// A blend shows the appearance mark once it has a stroke of its own, as a group does.
#[test]
fn a_blend_with_its_own_stroke_shows_the_appearance_mark() {
    let (mut app, _, [a, b]) = two_rects();
    let made = app.session.execute("object.blend.make", &json!({"ids": [a.0, b.0]})).unwrap();
    let blend = NodeId(made["id"].as_u64().unwrap());
    // A new blend has Knockout Group on, which shows the mark by itself.
    app.session.execute("transparency.set", &json!({"ids": [blend.0], "knockout": "neutral"})).unwrap();
    let styled = |app: &VectorcraftApp| super::rows::has_styled_target(app.session.active().unwrap().doc.node(blend).unwrap());
    assert!(!styled(&app), "the blend has no appearance of its own");
    app.session.execute("appearance.addStroke", &json!({"ids": [blend.0]})).unwrap();
    assert!(styled(&app));
}

/// Hover and accessibility explain the mark without replacing the contextual row name; the same
/// native cell still targets its art, while selecting other art leaves its own appearance intact.
#[test]
fn appearance_marker_names_its_state_and_keeps_targeting_actions() {
    use crate::tests::panel_harness::Panel;
    struct RestoreLanguage(crate::i18n::Lang);
    impl Drop for RestoreLanguage {
        fn drop(&mut self) {
            crate::i18n::set_current(self.0);
        }
    }
    let _language = RestoreLanguage(crate::i18n::current());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    let mut panel = Panel::new(app, show);
    let idle = "Target appearance: not targeted, additional appearance or transparency";
    let active = "Target appearance: targeted, additional appearance or transparency";
    assert_eq!(panel.description("Target A").as_deref(), Some(idle));
    assert_eq!(panel.description("Target B").as_deref(), Some("Target appearance: not targeted, basic appearance"));
    assert_eq!(panel.toggled("Target A"), Some(craft::behavior::Mixed::Same(false)));
    let before = {
        let app = panel.app();
        (app.session.active().unwrap().selection.clone(), undo_len(&app))
    };
    panel.hover("Target A");
    panel.advance(2.0);
    panel.frame();
    let (shapes, _) = panel.paint_at(1.0);
    assert!(shapes.iter().any(|s| matches!(s, egui::Shape::Text(t) if t.galley.text() == idle)), "the native tooltip explains the mark");
    {
        let app = panel.app();
        assert_eq!((app.session.active().unwrap().selection.clone(), undo_len(&app)), before, "hover changes no selection or history");
    }
    panel.click("Target A");
    assert_eq!(targeted(&panel.app()), (Some(a), vec![a]));
    assert_eq!(panel.description("Target A").as_deref(), Some(active));
    assert_eq!(panel.toggled("Target A"), Some(craft::behavior::Mixed::Same(true)));
    panel.click("Target B");
    assert_eq!(panel.description("Target A").as_deref(), Some(idle));
    assert_eq!(panel.description("Target B").as_deref(), Some("Target appearance: targeted, basic appearance"));
    assert_eq!(panel.toggled("Target B"), Some(craft::behavior::Mixed::Same(true)));
    assert!(target_marks_painted(&mut panel, "Target A").iter().any(|m| m.1), "the appearance stays after targeting other art");
}

/// The marker's native cell retains appearance move and Alt-copy admission and payloads.
#[test]
fn dragging_a_target_circle_moves_or_copies_the_appearance() {
    use crate::tests::panel_harness::Panel;
    let (mut app, layer, [a, b]) = two_rects();
    name_row(&mut app, layer, "Layer");
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    let mut panel = Panel::new(app, show);
    let opacity = |app: &VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().opacity;
    panel.drag("Target A", "Target B", egui::Modifiers::ALT);
    {
        let app = panel.app();
        assert!((opacity(&app, a) - 0.3).abs() < 1e-6 && (opacity(&app, b) - 0.3).abs() < 1e-6);
    }
    panel.drag("Target B", "Target Layer", egui::Modifiers::NONE);
    let app = panel.app();
    assert!((opacity(&app, layer) - 0.3).abs() < 1e-6 && opacity(&app, b) == 1.0);
}

/// The rows find which nodes hold selected art once per revision: frames that change nothing walk no node for the
/// selection squares, and a new selection walks the tree once.
#[test]
fn idle_frames_walk_no_node_for_the_selection_squares() {
    use crate::tests::panel_harness::Panel;
    let visits = || super::rows::HOLDING_VISITS.with(std::cell::Cell::get);
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    app.session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert_eq!(squares(&panel.app(), &[layer, sub, g, b, a, c]), (vec![b], vec![layer, sub, g]), "the layers and the group hold B");
    let before = visits();
    for _ in 0..10 {
        panel.frame();
    }
    assert_eq!(visits() - before, 0, "frames that change nothing walk no node");
    panel.app().session.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = visits();
    for _ in 0..5 {
        panel.frame();
    }
    assert!((1..=12).contains(&(visits() - before)), "a new selection walks the tree once: {}", visits() - before);
}

/// A selection change keeps the panel's display order: no row is asked for the rows inside it. Closing a row, Show
/// Layers Only and an edit build the order again, and the rows follow.
#[test]
fn a_selection_change_keeps_the_display_order() {
    use crate::tests::panel_harness::Panel;
    let calls = || super::model::CHILDREN_CALLS.with(std::cell::Cell::get);
    let (mut app, [_, sub, _, b, a, c]) = nested();
    for (id, name) in [(sub, "Sub"), (b, "B"), (a, "A"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    app.session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    let before = calls();
    panel.app().session.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    for _ in 0..3 {
        panel.frame();
    }
    assert_eq!(calls() - before, 0, "a selection change asks no row for its rows");
    assert!(panel.shows("A") && panel.shows("B"), "the rows stay");

    expand(&mut panel.app(), &json!({"ids": [sub.0], "open": false})).unwrap();
    let before = calls();
    panel.frame();
    panel.frame();
    assert!(calls() > before, "closing a row builds the order again");
    assert!(!panel.shows("A") && panel.shows("Sub") && panel.shows("C"), "the closed sublayer's rows are gone");

    panel.app().ui.layers_panel.layers_only = true;
    panel.frame();
    panel.frame();
    assert!(!panel.shows("C") && panel.shows("Sub"), "Show Layers Only leaves the objects out");

    panel.app().ui.layers_panel.layers_only = false;
    panel.app().session.execute("object.isolate", &json!({"id": sub.0})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows("Sub") && !panel.shows("C"), "isolation mode lists only the isolated sublayer");
    panel.app().session.execute("object.exitIsolation", &json!({})).unwrap();
    expand(&mut panel.app(), &json!({"ids": [sub.0], "open": true})).unwrap();
    let made = panel.app().session.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap();
    let d = NodeId(made["id"].as_u64().unwrap());
    name_row(&mut panel.app(), d, "D");
    panel.frame();
    panel.frame();
    assert!(panel.shows("D") && panel.shows("C"), "an edit lists the new object");
}

/// The order revision stays through a selection change and moves with the document, the open rows, Show Layers Only
/// and isolation mode.
#[test]
fn the_order_revision_follows_what_the_display_order_reads() {
    let order = |app: &VectorcraftApp| LayerRows::new(app, app.session.active().unwrap()).order_revision();
    let (mut app, [_, sub, g, b, a, _]) = nested();
    let first = order(&app);
    assert!(first.is_some(), "the rows report an order revision");
    app.session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(order(&app), first, "a selection change keeps it");
    app.session.execute("object.isolate", &json!({"id": sub.0})).unwrap();
    let isolated = order(&app);
    assert_ne!(isolated, first, "isolation mode moves it");
    app.session.execute("object.exitIsolation", &json!({})).unwrap();
    let left = order(&app);
    assert_ne!(left, isolated, "leaving isolation mode moves it");
    app.ui.layers_panel.layers_only = true;
    assert_ne!(order(&app), left, "Show Layers Only moves it");
    app.ui.layers_panel.layers_only = false;
    assert_eq!(order(&app), left, "and turning it off gives it back");
    expand(&mut app, &json!({"ids": [g.0], "open": false})).unwrap();
    let closed = order(&app);
    assert_ne!(closed, left, "closing a row moves it");
    name_row(&mut app, a, "A");
    assert_ne!(order(&app), closed, "an edit moves it");
}

/// With a blend and a ruler guide both selected, Delete in the rows deletes both, not only the
/// blend, and keeps the layer.
#[test]
fn delete_with_a_blend_and_a_guide_selected_deletes_both() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let blend = NodeId(app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap());
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let rows = DocLayers::new(&app, app.session.active().unwrap()).selection().layers;
    assert!(rows.contains(&RowId::Spine(blend)) && rows.contains(&RowId::Guide(0)), "{rows:?}");
    delete_the_selected_rows(&mut app, &ctx);
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(blend).is_none(), "Delete deletes the blend");
    assert!(doc.ruler_guides().is_empty(), "Delete deletes the guide too");
    assert!(doc.node(layer).is_some(), "Delete keeps the layer");
}

/// With a blend, a ruler guide and other art selected, and no row highlighted, Delete in the rows
/// deletes the blend and the guide the rows show, and leaves the other art.
#[test]
fn delete_with_a_blend_and_a_guide_selected_keeps_other_selected_art() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let blend = NodeId(app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap());
    let rect = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.add", json!({"ids": [blend.0]})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let rows = DocLayers::new(&app, app.session.active().unwrap()).selection().layers;
    assert!(rows.contains(&RowId::Spine(blend)) && rows.contains(&RowId::Guide(0)), "{rows:?}");
    assert!(!rows.contains(&RowId::Node(rect)), "{rows:?}");
    delete_the_selected_rows(&mut app, &ctx);
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(blend).is_none(), "Delete deletes the blend");
    assert!(doc.ruler_guides().is_empty(), "Delete deletes the guide");
    assert!(doc.node(rect).is_some(), "the rectangle the rows don't show stays");
}

/// In isolation mode, Delete Selection with a ruler guide selected and no row highlighted deletes
/// nothing outside the isolated art: the guide and the art stay.
#[test]
fn delete_selection_in_isolation_mode_keeps_a_selected_guide_outside_it() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let _ = app.run("ui.layerDelete", json!({}));
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.ruler_guides().len(), 1, "the guide outside the isolated group stays");
    assert!([layer, group, a, b].iter().all(|id| doc.node(*id).is_some()), "nothing else is deleted");
}

/// In isolation mode, Delete in the rows with a blend in the isolated group and a ruler guide
/// selected deletes the blend and keeps the guide.
#[test]
fn delete_in_isolation_mode_keeps_a_selected_guide_and_deletes_the_blend() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    let blend = NodeId(app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap());
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    let rows = DocLayers::new(&app, app.session.active().unwrap()).selection().layers;
    assert!(rows.contains(&RowId::Spine(blend)) && rows.contains(&RowId::Guide(0)), "{rows:?}");
    delete_the_selected_rows(&mut app, &ctx);
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(blend).is_none(), "Delete deletes the blend in the isolated group");
    assert_eq!(doc.ruler_guides().len(), 1, "Delete keeps the guide in isolation mode");
}

/// In isolation mode, Delete in the rows with only a ruler guide selected keeps the guide, as
/// Delete Selection does there.
#[test]
fn delete_in_isolation_mode_keeps_a_selected_guide() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(DocLayers::new(&app, app.session.active().unwrap()).selection().layers, [RowId::Guide(0)]);
    delete_the_selected_rows(&mut app, &ctx);
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.ruler_guides().len(), 1, "the guide stays in isolation mode");
    assert!([layer, group, a, b].iter().all(|id| doc.node(*id).is_some()), "nothing else is deleted");
}

/// The Layers panel beside the Swatches panel, for comparing their footer icons.
fn layers_and_swatches(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    show(app, ui);
    crate::panels::swatches::show(app, ui);
}

/// The texture of the icon drawn inside `rect`, and the part of it the icon shows: icons share packed atlas pages.
fn icon_texture(shapes: &[egui::Shape], rect: egui::Rect) -> (egui::TextureId, egui::Rect) {
    shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() && rect.contains_rect(mesh.calc_bounds()) => {
                let uv: Vec<egui::Pos2> = mesh.vertices.iter().map(|v| v.uv).collect();
                Some((mesh.texture_id, egui::Rect::from_points(&uv)))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no icon drawn in {rect:?}"))
}

/// Create New Layer shows the icon the other panels' new-item buttons show (here New Swatch), and Create New
/// Sublayer shows a different one, so the generic new-item glyph adds a layer rather than a sublayer. A click on
/// each makes a layer directly above the current one and a sublayer inside it.
#[test]
fn the_new_item_icon_makes_a_layer_and_the_sublayer_button_has_its_own() {
    use crate::tests::panel_harness::Panel;

    let (app, layer, _) = two_rects();
    let mut panel = Panel::new(app, layers_and_swatches);
    let (shapes, _) = panel.paint_at(2.0);
    let new_item = icon_texture(&shapes, panel.rect("New Swatch"));
    let new_layer = icon_texture(&shapes, panel.rect("Create New Layer"));
    let new_sublayer = icon_texture(&shapes, panel.rect("Create New Sublayer"));
    assert_eq!(new_layer, new_item, "Create New Layer shows the new-item icon");
    assert_ne!(new_sublayer, new_item, "Create New Sublayer does not show the new-item icon");

    panel.click("Create New Layer");
    let added = {
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        let ids: Vec<NodeId> = doc.layers.iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 2, "a top-level layer is added");
        assert_eq!(ids[0], layer, "directly above the current layer");
        assert!(doc.node(layer).unwrap().children().into_iter().flatten().all(|c| !c.is_layer()), "and not inside it");
        ids[1]
    };
    panel.click("Create New Sublayer");
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 2, "no top-level layer is added");
    assert!(doc.node(added).unwrap().children().into_iter().flatten().any(|c| c.is_layer()), "a sublayer goes inside the current layer");
}
