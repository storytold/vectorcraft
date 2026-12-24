//! The paste chords (egui reports every Cmd+V chord as a paste, not as its key).

use egui::{Event, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;

use super::synthetic::key_frame_output;
use crate::VectorcraftApp;

/// One whole frame with `modifiers` held and `events` → the text it copied.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, modifiers: Modifiers, events: Vec<Event>) -> Option<String> {
    let events = std::iter::once(Event::ModifiersChanged(modifiers)).chain(events).collect();
    let out = key_frame_output(app, ctx, events);
    out.platform_output.commands.into_iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t) } else { None })
}

fn last_object_bounds(app: &VectorcraftApp) -> craft_geom::Rect {
    let st = app.session.active().unwrap();
    let id = st.doc.layers[0].children().unwrap().last().unwrap().id;
    st.doc.node(id).unwrap().geometric_bounds().unwrap()
}

#[test]
fn cmd_shift_v_pastes_in_place() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400, "artboards": 2})).unwrap();
    let board = app.session.doc().unwrap().doc.artboards[1].rect;
    let id = app.run("shape.rectangle", json!({"x": board.x0 + 10.25, "y": board.y0 + 20.5, "width": 30.75, "height": 30})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let source = last_object_bounds(&app);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, Modifiers::NONE, vec![]);
    app.views[0].artboard = 1;
    // With no clipboard of the host's, the copy's text goes out through egui, which hands it to the system clipboard. The
    // chord's command runs after its pass, so the text may go out with the next one.
    let copied = frame(&mut app, &ctx, Modifiers::COMMAND, vec![Event::Copy]);
    let svg = copied.or_else(|| frame(&mut app, &ctx, Modifiers::COMMAND, vec![])).expect("copy publishes SVG");
    // The text egui read from the clipboard comes with the chord still held.
    frame(&mut app, &ctx, Modifiers::COMMAND | Modifiers::SHIFT, vec![Event::Paste(svg.clone())]);
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 2);
    assert_eq!(last_object_bounds(&app), source, "Cmd+Shift+V pastes in place");
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 3);
    assert_eq!(last_object_bounds(&app), source, "Edit > Paste in Place also overlaps the source on this artboard");
    frame(&mut app, &ctx, Modifiers::COMMAND, vec![Event::Paste(svg)]);
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 4);
    assert_ne!(last_object_bounds(&app).origin(), source.origin(), "Cmd+V pastes offset or centred");
}

/// Two objects can both lie on the pasteboard even when their combined bounds straddle an artboard.
#[test]
fn paste_in_place_keeps_pasteboard_objects_where_they_were() {
    for (copy, via_engine) in [("edit.copy", false), ("edit.cut", false), ("edit.copy", true)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
        let board = app.session.doc().unwrap().doc.artboards[0].rect;
        let ids = [board.y0 - 40.0, board.y1 + 20.0]
            .map(|y| app.run("shape.rectangle", json!({"x": board.x0 + 20.0, "y": y, "width": 20, "height": 20})).unwrap()["id"].clone());
        app.run("select.set", json!({"ids": ids})).unwrap();
        let bounds = |app: &VectorcraftApp| {
            let st = app.session.doc().unwrap();
            let mut bounds: Vec<_> = st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().geometric_bounds().unwrap()).collect();
            bounds.sort_by(|a, b| a.y0.total_cmp(&b.y0));
            bounds
        };
        let source = bounds(&app);
        assert_eq!(source.len(), 2, "both pasteboard objects are selected");
        app.views[0].artboard = 0;
        if via_engine {
            app.session.execute(copy, &json!({})).unwrap();
        } else {
            app.run(copy, json!({})).unwrap();
        }
        app.views[0].artboard = 1;
        let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
        let before = count(&app);
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        assert_eq!(count(&app), before + source.len(), "Paste in Place inserts the two copied objects");
        assert_eq!(bounds(&app), source, "after {copy}, the pasteboard artwork keeps its exact bounds");
    }
}
