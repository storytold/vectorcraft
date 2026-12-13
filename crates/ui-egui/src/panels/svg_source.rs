//! The dockable live SVG editor.

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::display::Text;
use craft::ui::text::TextField;
use serde_json::json;

use crate::VectorcraftApp;

pub const ID: &str = "svgSource";

#[derive(Clone, Debug, Default)]
pub(crate) struct Editor {
    key: Option<(u64, u64)>,
    source: String,
    draft: String,
    try_at: Option<f64>,
    error: Option<String>,
}

fn load(app: &mut VectorcraftApp, editor: &mut Editor, key: (u64, u64)) {
    editor.key = Some(key);
    editor.try_at = None;
    match app.run("document.svgSource", json!({})) {
        Ok(result) => {
            editor.source = result["source"].as_str().unwrap_or_default().to_owned();
            editor.draft.clone_from(&editor.source);
            editor.error = None;
        }
        Err(error) => {
            editor.source.clear();
            editor.draft.clear();
            editor.error = Some(error);
        }
    }
}

pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let Some(key) = app.session.active().map(|st| (st.uid, st.revision)) else {
        Text::new(tl!("Open a document to edit its SVG source.")).show(ui);
        return;
    };
    let mut editor = std::mem::take(&mut app.ui.svg_source_editor);
    let refresh = Button::new(tl!("Refresh")).show(ui).clicked();
    if refresh || editor.key.is_none_or(|old| old.0 != key.0) || (editor.key != Some(key) && editor.draft == editor.source) {
        load(app, &mut editor, key);
    } else if editor.key != Some(key) {
        editor.error = Some(tl!("The document changed. Refresh SVG Source before editing.").to_string());
        editor.try_at = None;
    }
    let now = ui.input(|i| i.time);
    let lines = ((ui.available_height() - 38.0) / 18.0).clamp(4.0, 40.0) as usize;
    let field = TextField::new(tl!("SVG Source"), Bind::given(editor.draft.clone()))
        .id_salt(key.0)
        .lines(lines)
        .max_lines(lines)
        .mono()
        .limit(vectorcraft_svg::source::MAX_BYTES)
        .enabled(!editor.source.is_empty())
        .show(ui);
    if let Some(text) = field.events.landed().filter(|text| **text != editor.draft) {
        editor.draft.clone_from(text);
        editor.try_at = Some(now + 0.3);
    }
    if let Some(try_at) = editor.try_at {
        if now >= try_at {
            editor.try_at = None;
            if let Some((uid, revision)) = editor.key {
                let input = json!({"uid":uid,"revision":revision,"source":editor.draft});
                match app.run("document.editSvgSource", input) {
                    Ok(result) => {
                        if result["changed"].as_u64() == Some(0) {
                            editor.source.clone_from(&editor.draft);
                            editor.error = None;
                        } else if let Some(next) = app.session.active().map(|st| (st.uid, st.revision)) {
                            load(app, &mut editor, next);
                        }
                    }
                    Err(error) => editor.error = Some(error),
                }
            }
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(try_at - now));
        }
    }
    if let Some(error) = &editor.error {
        Text::new(error.clone()).show(ui);
    }
    app.ui.svg_source_editor = editor;
}
