//! The dockable live SVG editor.

use std::collections::HashMap;

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::display::Text;
use craft::ui::text::TextField;
use serde_json::json;

use crate::VectorcraftApp;

pub const ID: &str = "svgSource";

#[derive(Clone, Debug, Default)]
pub(crate) struct Editor {
    current: Draft,
    parked: HashMap<u64, Draft>,
    document_count: usize,
}

#[derive(Clone, Debug, Default)]
struct Draft {
    key: Option<(u64, u64)>,
    source: String,
    draft: String,
    try_at: Option<f64>,
    error: Option<String>,
}

impl Editor {
    fn show_document(&mut self, uid: u64, documents: &[vectorcraft_engine::DocState]) {
        if self.document_count != documents.len() {
            self.parked.retain(|uid, _| documents.iter().any(|doc| doc.uid == *uid));
            self.document_count = documents.len();
        }
        if let Some((previous, _)) = self.current.key
            && previous != uid
        {
            let restored = self.parked.remove(&uid).unwrap_or_default();
            let leaving = std::mem::replace(&mut self.current, restored);
            // A clean projection can be regenerated. Keep unsaved text only for open documents.
            if leaving.draft != leaving.source && documents.iter().any(|doc| doc.uid == previous) {
                self.parked.insert(previous, leaving);
            }
        }
    }
}

fn load(app: &mut VectorcraftApp, editor: &mut Draft, key: (u64, u64)) {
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
        if app.session.documents().is_empty() {
            app.ui.svg_source_editor = Editor::default();
        }
        Text::new(tl!("Open a document to edit its SVG source.")).show(ui);
        return;
    };
    app.ui.svg_source_editor.show_document(key.0, app.session.documents());
    let mut editor = std::mem::take(&mut app.ui.svg_source_editor.current);
    let refresh = Button::new(tl!("Refresh")).show(ui).clicked();
    if refresh || editor.key.is_none() || (editor.key != Some(key) && editor.draft == editor.source) {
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
    app.ui.svg_source_editor.current = editor;
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    #[test]
    fn large_svg_source_still_registers_and_paints_its_editor() {
        const SOURCE: &str = "SVG Source";
        const EDITOR: Role = Role::MULTILINE_TEXT_INPUT;
        const FIRST_PATH: &str = "svg-source-viewport-first-path-0000";
        let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">"#);
        for n in 0..1000 {
            writeln!(svg, r#"<path id="svg-source-viewport-first-path-{n:04}" d="M10 10 C20 10 30 50 50 10 L60 60 Z"/>"#).unwrap();
        }
        svg.push_str("</svg>");
        let mut session = Session::new();
        session.add_document(vectorcraft_svg::import(&svg).unwrap(), None);
        let mut app = VectorcraftApp::new(session, Default::default());
        let projection = app.run("document.svgSource", json!({})).unwrap();
        let source = projection["source"].as_str().unwrap();
        assert!(source.contains(FIRST_PATH), "the fixture contains the editable first path");

        let room = egui::vec2(300.0, 360.0);
        let mut panel = Panel::new(app, show);
        panel.room(room).frame();
        assert!(panel.shows_role(SOURCE, EDITOR), "the large projection still registers its editor");
        let bounds = panel.rect_role(SOURCE, EDITOR);
        let clip = panel.seen_rect_role(SOURCE, EDITOR).unwrap();
        assert!(clip.is_positive() && bounds.height() <= room.y, "the editor is visible and fits its dock room");

        let painted = panel.texts().into_iter().find(|(text, _)| text.contains(FIRST_PATH)).expect("the source is painted");
        assert!(painted.1.intersects(clip), "the painted SVG overlaps the visible editor");
    }

    #[test]
    fn switching_documents_preserves_pending_and_invalid_svg_drafts() {
        const SOURCE: &str = "SVG Source";
        const INPUT: Role = Role::MULTILINE_TEXT_INPUT;
        let document = |id| {
            vectorcraft_svg::import(&format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path id="{id}" d="M10 10 L50 50"/></svg>"#
            ))
            .unwrap()
        };
        let mut session = Session::new();
        session.add_document(document("first"), None);
        session.add_document(document("second"), None);
        assert!(session.set_active(0));
        let mut panel = Panel::new(VectorcraftApp::new(session, Default::default()), show);
        panel.room(egui::vec2(400.0, 360.0)).frame();

        let original = panel.value_role(SOURCE, INPUT).unwrap();
        let pending = original.replace("id=\"first\"", "id=\"first-edited\"");
        assert_ne!(pending, original);
        panel.click_role(SOURCE, INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&pending);
        assert_eq!(panel.value_role(SOURCE, INPUT).as_deref(), Some(pending.as_str()));

        assert!(panel.app().session.set_active(1));
        panel.frame();
        let other = panel.value_role(SOURCE, INPUT).unwrap();
        assert!(other.contains("id=\"second\""));
        let invalid = format!("{other}<unfinished");
        panel.click_role(SOURCE, INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&invalid);
        panel.advance(0.4);
        panel.frame();
        assert_eq!(panel.value_role(SOURCE, INPUT).as_deref(), Some(invalid.as_str()));

        assert!(panel.app().session.set_active(0));
        panel.frame();
        panel.advance(0.4);
        panel.frame();
        let source = panel.app().run("document.svgSource", json!({})).unwrap();
        assert!(source["source"].as_str().unwrap().contains("id=\"first-edited\""));

        assert!(panel.app().session.set_active(1));
        panel.frame();
        assert_eq!(panel.value_role(SOURCE, INPUT).as_deref(), Some(invalid.as_str()));
        let source = panel.app().run("document.svgSource", json!({})).unwrap();
        assert_eq!(source["source"].as_str().unwrap(), other);
    }

    #[test]
    fn replacing_a_closed_document_prunes_its_draft_even_with_the_same_count() {
        let mut session = Session::new();
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        let first = session.documents()[0].uid;
        let second = session.documents()[1].uid;
        let mut editor = Editor::default();
        editor.show_document(first, session.documents());
        editor.current = Draft { key: Some((first, 1)), source: "source".into(), draft: "partial".into(), ..Default::default() };
        editor.show_document(second, session.documents());
        assert_eq!(editor.parked.get(&first).map(|d| d.draft.as_str()), Some("partial"));
        assert!(session.close_document(0));
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        editor.show_document(second, session.documents());
        assert!(!editor.parked.contains_key(&first));
    }
}
