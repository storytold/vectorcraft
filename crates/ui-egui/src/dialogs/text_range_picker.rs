//! Initial paint for the full Fill picker when the Type tool has solid text selected.

use serde_json::Value;
use vectorcraft_color::Paint;

use crate::VectorcraftApp;
use crate::panels::{character, current_paints};

/// Opens the picker on the selected text's solid fill in place of the fill proxy's, with its target
/// and write path unchanged.
pub fn open(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let mut selected = None;
    if (params.is_null() || params.is_object())
        && params.get("color").is_none()
        && params.get("artboard").is_none_or(Value::is_null)
        && !crate::menus::opt_bool(params, "stroke")?.unwrap_or(!app.session.fill_active)
    {
        selected = selected_solid_fill(app)?;
    }
    super::color_picker::open_on(app, params, selected)
}

fn selected_solid_fill(app: &mut VectorcraftApp) -> Result<Option<Paint>, String> {
    // The tool's range can extend into unapplied text. Reading the committed text first can turn it into a caret.
    let options = app.session.tool_options();
    let range = options["start"].as_u64().zip(options["end"].as_u64());
    if options["editing"].as_u64().is_none() || !range.is_some_and(|(start, end)| start < end) {
        return Ok(None);
    }
    // A gradient proxy may choose its own stop or freeform target.
    if matches!(current_paints(app).0, Paint::Gradient(_)) {
        return Ok(None);
    }
    let Some((_, start, end)) = character::text_editing_kept(app)? else { return Ok(None) };
    if start >= end || matches!(current_paints(app).0, Paint::Gradient(_)) {
        return Ok(None);
    }
    Ok(character::shared(app, |style| style.fill.clone()).filter(|fill| matches!(fill, Paint::Solid { .. })))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{NodeId, NodeKind, TextRun};
    use vectorcraft_engine::Session;
    use vectorcraft_tools::Action;

    use super::*;
    use crate::panels::srgba;

    fn fixture() -> (VectorcraftApp, egui::Context, NodeId) {
        let ctx = crate::testing::ui_context();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        // Original synthetic text and paints from the issue's stock replay.
        let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "AAAA BBBB"})).unwrap()["id"].as_u64().unwrap());
        app.run("paint.setFill", json!({"ids": [id.0], "color": "#ffffff"})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.apply_actions(vec![Action::Notify("text.editNew".into())]).unwrap();
        select(&mut app, 5, 9);
        character::end_typing(&mut app);
        assert_eq!(character::text_editing(&app), Some((id, 5, 9)));
        app.run("paint.setFill", json!({"color": "#8030c0"})).unwrap();
        (app, ctx, id)
    }

    fn select(app: &mut VectorcraftApp, start: usize, end: usize) {
        app.session.set_tool_option("select", &json!({"start": start, "end": end}));
    }

    fn runs(app: &VectorcraftApp, id: NodeId) -> &[TextRun] {
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(id).unwrap().kind else {
            panic!("expected the original text object");
        };
        &text.runs
    }

    fn open_fill(app: &mut VectorcraftApp, params: Value, expected: &str) {
        app.run("ui.colorPicker", params).unwrap();
        let picker = app.color_dialogs.pickers.last().unwrap();
        assert_eq!(picker.start, srgba(&Color::from_hex(expected).unwrap()));
    }

    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
        let mut out = ctx.run_ui(Default::default(), |ui| super::super::color_picker::pump(app, ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn fill_picker_opens_on_the_selected_solid_text_range() {
        let (mut app, ctx, id) = fixture();
        let before = runs(&app, id).to_vec();
        assert_eq!(before.iter().map(|run| run.text.as_str()).collect::<Vec<_>>(), ["AAAA ", "BBBB"]);
        assert_eq!(before[0].style.fill.color(), Color::from_hex("#ffffff"));
        assert_eq!(before[1].style.fill.color(), Color::from_hex("#8030c0"));
        let undo_len = app.session.doc().unwrap().history.undo.len();

        open_fill(&mut app, json!({"stroke": false}), "#8030c0");
        let picker = app.color_dialogs.pickers.last().unwrap().id;
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, picker, "color", json!("#30c03e")).unwrap());
        frame(&mut app, &ctx);
        assert_eq!(runs(&app, id)[0], before[0], "preview preserves the first run");
        let mut expected = before.clone();
        expected[1].style.fill = Paint::solid(Color::from_hex("#30c03e").unwrap());
        assert_eq!(runs(&app, id), expected, "preview changes only the selected run's fill");
        assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, picker)));
        frame(&mut app, &ctx);
        assert_eq!(runs(&app, id), expected, "confirmation keeps the same targeted change");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(runs(&app, id), before, "one Undo restores both runs");
    }

    /// OK with the color left as it opened keeps the selected characters' swatch link and tint. With
    /// the type object selected, whose runs differ, every run takes the first run's fill.
    #[test]
    fn unchanged_ok_keeps_the_selected_texts_swatch_and_recolors_differing_runs() {
        let (mut app, ctx, id) = fixture();
        app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "spot": true})).unwrap();
        app.run("paint.setFill", json!({"swatch": "Ink", "tint": 40})).unwrap();
        let before = runs(&app, id).to_vec();
        assert!(matches!(&before[1].style.fill, Paint::Solid { swatch: Some(name), .. } if name == "Ink"));
        let undo_len = app.session.doc().unwrap().history.undo.len();
        let confirm = |app: &mut VectorcraftApp| {
            app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
            frame(app, &ctx);
            let picker = app.color_dialogs.pickers.last().unwrap().id;
            assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, picker)));
            frame(app, &ctx);
        };
        confirm(&mut app);
        assert_eq!(runs(&app, id), before);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len);

        app.session.select_tool("selection", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        confirm(&mut app);
        assert!(runs(&app, id).iter().all(|run| run.style.fill == before[0].style.fill));
    }

    #[test]
    fn implicit_fill_picker_uses_the_selected_new_typing_and_keeps_its_undo() {
        let (mut app, ctx, id) = fixture();
        app.session.fill_active = true;
        let stored = runs(&app, id).to_vec();
        app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
        select(&mut app, 9, 9);
        let view = app.view_info();
        app.session.tool_text("CC", view).unwrap();
        select(&mut app, 9, 11);
        let pending = app.session.tool_options();
        assert_eq!(pending["typing"], json!(true));
        assert_eq!((pending["start"].as_u64(), pending["end"].as_u64()), (Some(9), Some(11)));
        assert_eq!(character::text_editing(&app), Some((id, 9, 11)));
        let typed = runs(&app, id).to_vec();
        assert_eq!(typed.iter().map(|run| run.text.as_str()).collect::<Vec<_>>(), ["AAAA ", "BBBBCC"]);
        let undo_before_typing = app.session.doc().unwrap().history.undo.len();

        assert_eq!(app.run("ui.colorPicker", json!({"stroke": "no"})).unwrap_err(), "`stroke` must be true or false");
        assert_eq!(app.session.tool_options(), pending);
        assert_eq!(runs(&app, id), typed);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_before_typing);

        // An explicitly supplied color still takes precedence and does not commit the typing.
        open_fill(&mut app, json!({"stroke": false, "color": "#205ea0"}), "#205ea0");
        let picker = app.color_dialogs.pickers.last().unwrap().id;
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, picker)));
        frame(&mut app, &ctx);
        assert_eq!(app.session.tool_options()["typing"], json!(true));
        assert_eq!(runs(&app, id), typed);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_before_typing);

        open_fill(&mut app, json!({"stroke": false}), "#8030c0");
        assert_eq!(character::text_editing(&app), Some((id, 9, 11)));
        let committed = runs(&app, id).to_vec();
        assert_eq!(committed.iter().map(|run| run.text.as_str()).collect::<String>(), "AAAA BBBBCC");
        let undo_after_typing = app.session.doc().unwrap().history.undo.len();
        assert_eq!(undo_after_typing, undo_before_typing + 1);

        let picker = app.color_dialogs.pickers.last().unwrap().id;
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, picker, "color", json!("#30c03e")).unwrap());
        frame(&mut app, &ctx);
        let recolored = runs(&app, id).to_vec();
        let green = Paint::solid(Color::from_hex("#30c03e").unwrap());
        assert_eq!(recolored.iter().map(|run| run.text.as_str()).collect::<Vec<_>>(), ["AAAA ", "BBBB", "CC"]);
        assert_eq!(&recolored[..2], stored.as_slice(), "the earlier white and purple text stays unchanged");
        assert_eq!(recolored[2].style.fill, green);
        assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, picker)));
        frame(&mut app, &ctx);
        assert_eq!(runs(&app, id), recolored);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_after_typing + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(runs(&app, id), committed, "undoing the color keeps the committed typing");
    }

    #[test]
    fn fill_picker_keeps_fallback_for_object_caret_and_mixed_text() {
        let (mut app, ctx, id) = fixture();
        let before = runs(&app, id).to_vec();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        let cancel = |app: &mut VectorcraftApp| {
            let picker = app.color_dialogs.pickers.last().unwrap().id;
            assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, picker)));
            frame(app, &ctx);
        };

        open_fill(&mut app, json!({"stroke": false, "color": "#205ea0"}), "#205ea0");
        cancel(&mut app);
        for (start, end) in [(0, 9), (6, 6)] {
            select(&mut app, start, end);
            open_fill(&mut app, json!({"stroke": false}), "#ffffff");
            cancel(&mut app);
        }
        app.session.select_tool("selection", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        open_fill(&mut app, json!({"stroke": false}), "#ffffff");
        cancel(&mut app);
        assert_eq!(runs(&app, id), before);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len);
    }
}
