//! The dockable live SVG editor.

use std::collections::HashMap;

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Politeness, Props as _, Scroll, Show as _, ShowContainer as _, Sizing, announce};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::style::TypeRole;
use craft::ui::text::TextField;
use serde_json::json;

use crate::VectorcraftApp;

pub const ID: &str = "svgSource";

#[derive(Clone, Debug, Default)]
pub(crate) struct Editor {
    current: Draft,
    parked: HashMap<u64, Draft>,
}

#[derive(Clone, Debug, Default)]
struct Draft {
    key: Option<(u64, u64)>,
    identity: String,
    source: String,
    draft: String,
    try_at: Option<f64>,
    error: Option<String>,
    /// What `source` does not keep of the drawing, in English.
    warnings: Vec<String>,
    /// Those of `warnings` that screen readers have been told.
    announced: Vec<String>,
}

impl Draft {
    /// Tells screen readers the warnings that were not in the notes before.
    fn announce_warnings(&mut self, ui: &egui::Ui) {
        if self.error.is_some() {
            self.announced.clear();
            return;
        }
        if self.announced == self.warnings || ui.is_sizing_pass() {
            return;
        }
        for warning in self.warnings.iter().filter(|w| !self.announced.contains(w)) {
            announce(ui.ctx(), crate::i18n::msg(warning), Politeness::Polite);
        }
        self.announced.clone_from(&self.warnings);
    }

    fn dirty(&self) -> bool {
        (self.try_at.is_some() || self.error.is_some()) && self.draft != self.source
    }
}

impl Editor {
    pub(crate) fn retain_documents(&mut self, documents: &[vectorcraft_engine::DocState]) {
        let open = |uid| documents.iter().any(|doc| doc.uid == uid);
        self.parked.retain(|uid, _| open(*uid));
        if self.current.key.is_some_and(|(owner, _)| !open(owner)) {
            self.current = Draft::default();
        }
    }

    fn draft_for(&self, uid: u64) -> Option<&Draft> {
        if self.current.key.is_some_and(|(owner, _)| owner == uid) { Some(&self.current) } else { self.parked.get(&uid) }
    }

    pub(crate) fn dirty_for(&self, uid: u64) -> bool {
        self.draft_for(uid).is_some_and(Draft::dirty)
    }

    /// Whether document `uid` has a draft that has not been tried yet. A draft whose last apply
    /// failed is not pending: it waits for the next edit in the panel or a save the user asks for.
    pub(crate) fn pending_for(&self, uid: u64) -> bool {
        self.draft_for(uid).is_some_and(|draft| draft.try_at.is_some() && draft.draft != draft.source)
    }

    fn show_document(&mut self, uid: u64, documents: &[vectorcraft_engine::DocState]) {
        self.retain_documents(documents);
        if self.current.key.is_some_and(|(owner, _)| owner == uid) {
            return;
        }
        let mut restored = self.parked.remove(&uid).unwrap_or_default();
        // Returning to a parked draft announces its notes again.
        restored.announced.clear();
        let leaving = std::mem::replace(&mut self.current, restored);
        // A clean projection can be regenerated. Keep typed text for open documents, also when its
        // apply changed nothing and it no longer counts as unsaved.
        if leaving.draft != leaving.source
            && let Some((previous, _)) = leaving.key
        {
            self.parked.insert(previous, leaving);
        }
    }
}

fn load(app: &mut VectorcraftApp, editor: &mut Draft, key: (u64, u64)) {
    editor.key = Some(key);
    editor.try_at = None;
    match app.run("document.svgSource", json!({})) {
        Ok(result) => {
            editor.identity = result["identity"].as_str().unwrap_or_default().to_owned();
            editor.source = result["source"].as_str().unwrap_or_default().to_owned();
            editor.draft.clone_from(&editor.source);
            editor.warnings = crate::io::notes_of(&result);
            editor.error = None;
        }
        Err(error) => {
            editor.source.clear();
            editor.draft.clear();
            editor.warnings.clear();
            editor.error = Some(error);
        }
    }
}

fn apply_pending(app: &mut VectorcraftApp, editor: &mut Draft, key: (u64, u64)) {
    let Some((uid, revision)) = editor.key.filter(|(uid, _)| *uid == key.0) else { return };
    editor.try_at = None;
    let mut input = json!({"uid":uid,"revision":revision,"identity":editor.identity,"source":editor.draft});
    if revision != key.1 {
        input["baseSource"] = json!(editor.source);
    }
    match app.run("document.editSvgSource", input) {
        Ok(result) if result["changed"].as_u64() == Some(0) => {
            editor.key = Some(key);
            editor.error = None;
            // The draft stays. A newer document can lose something else in the same source.
            if revision != key.1
                && let Ok(shown) = app.run("document.svgSource", json!({}))
            {
                editor.warnings = crate::io::notes_of(&shown);
            }
        }
        Ok(_) => {
            if let Some(next) = app.session.active().map(|st| (st.uid, st.revision)) {
                load(app, editor, next);
            }
        }
        Err(error) => editor.error = Some(error),
    }
}

/// Validate against the confirmed document before discarding a dialog preview or applying a pending draft.
/// Report any draft left out of the save.
pub(crate) fn prepare_for_save(
    app: &mut VectorcraftApp,
    validate: impl FnOnce(&vectorcraft_engine::Session) -> vectorcraft_engine::Result<()>,
) -> vectorcraft_engine::Result<Option<&'static str>> {
    let Some(st) = app.session.active() else { return Ok(None) };
    let uid = st.uid;
    let pending = app.ui.svg_source_editor.dirty_for(uid);
    let preview = st.interaction.as_ref().is_some_and(|it| it.dialog_preview);
    if !pending && !preview {
        return Ok(None);
    }
    validate(&app.session)?;
    let preview_identity = if preview && pending { st.svg_source_draft_identity() } else { None };
    app.session.discard_dialog_preview()?;
    if !pending {
        return Ok(None);
    }
    let st = app.session.doc()?;
    let key = (uid, st.revision);
    app.ui.svg_source_editor.show_document(uid, app.session.documents());
    let mut editor = std::mem::take(&mut app.ui.svg_source_editor.current);
    // Allow this rollback alone. The draft still has to match the confirmed SVG exactly.
    if preview_identity.as_deref() == Some(editor.identity.as_str())
        && let Some(identity) = st.svg_source_draft_identity()
    {
        editor.identity = identity;
    }
    apply_pending(app, &mut editor, key);
    let omitted = editor.dirty();
    app.ui.svg_source_editor.current = editor;
    Ok(omitted.then(|| tl!("The SVG Source draft was left out of the save. Open SVG Source to see the issue.")))
}

#[cfg(test)]
pub(crate) fn stage_draft_for_test(app: &mut VectorcraftApp, edit: impl FnOnce(&str) -> String) {
    let key = app.session.active().map(|st| (st.uid, st.revision)).unwrap();
    app.ui.svg_source_editor.show_document(key.0, app.session.documents());
    let mut editor = Draft::default();
    load(app, &mut editor, key);
    editor.draft = edit(&editor.source);
    assert_ne!(editor.draft, editor.source);
    editor.try_at = Some(0.3);
    app.ui.svg_source_editor.current = editor;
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
    if refresh || editor.key.is_none() || (editor.key != Some(key) && !editor.dirty()) {
        load(app, &mut editor, key);
    }
    let now = ui.input(|i| i.time);
    // An error takes the place of the notes. The field keeps at least four lines beside either.
    let noted = editor.error.is_none() && !editor.warnings.is_empty();
    let room = ui.available_height();
    let notes_room = (room / 3.0).clamp(36.0, 72.0);
    let lines = ((room - 38.0 - if noted { notes_room } else { 0.0 }) / 18.0).clamp(4.0, 40.0) as usize;
    let field = TextField::new(tl!("SVG Source"), Bind::given(editor.draft.clone()))
        .id_salt(key.0)
        .lines(lines)
        .max_lines(lines)
        .mono()
        .sizing(Sizing::FillWidth)
        .limit(vectorcraft_svg::source::MAX_BYTES)
        .enabled(!editor.source.is_empty())
        .show(ui);
    if let Some(text) = field.events.landed().filter(|text| **text != editor.draft) {
        editor.draft.clone_from(text);
        editor.try_at = (editor.draft != editor.source).then_some(now + 0.3);
        if editor.try_at.is_none() {
            editor.error = None;
        }
    }
    if let Some(try_at) = editor.try_at {
        if now >= try_at {
            apply_pending(app, &mut editor, key);
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(try_at - now));
        }
    }
    editor.announce_warnings(ui);
    if let Some(error) = &editor.error {
        Text::new(error.clone()).show(ui);
    } else if !editor.warnings.is_empty() {
        Stack::new().label(tl!("Notes")).fill_width().scroll(Scroll::vertical()).room_height(notes_room).show(ui, |ui, _| {
            for warning in &editor.warnings {
                Text::new(crate::i18n::msg(warning)).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
            }
        });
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

    /// The notes under the source belong to the source shown: they go with the art they are about, while
    /// another document is in front, and while an error takes their place. A note that appears is announced
    /// once. The field keeps four lines of room.
    #[test]
    fn the_notes_under_the_source_follow_the_document() {
        const SOURCE: &str = "SVG Source";
        const INPUT: Role = Role::MULTILINE_TEXT_INPUT;
        const NOTE: &str = "symbols nested too deep in one another are left out";
        let mut app = crate::tests_labels::app();
        let made = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mut nested = vectorcraft_doc::Document::clone(&app.session.active().unwrap().doc);
        let square = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
        let mut art = nested.node(square).unwrap().clone();
        // The file holds 49 symbols in one another.
        for level in 0..52 {
            let symbol = format!("Level {level}");
            art.id = nested.alloc_id();
            nested.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
            let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY };
            art = vectorcraft_doc::Node::new(nested.alloc_id(), kind);
        }
        let instance = art.id;
        let layer = nested.layers[0].id;
        nested.insert(Some(layer), usize::MAX, art).unwrap();
        app.session.add_document(nested, None);

        let noted = |panel: &Panel| !panel.painted(NOTE).is_empty();
        let told = |panel: &Panel| panel.statuses().iter().filter(|status| status.contains(NOTE)).count();
        let mut panel = Panel::new(app, show);
        for height in [150.0, 360.0] {
            panel.room(egui::vec2(300.0, height)).frame();
            panel.frame();
            assert!(noted(&panel), "the loss is named at a height of {height}");
            assert!(panel.rect_role(SOURCE, INPUT).height() >= 72.0, "the field keeps its lines at a height of {height}");
        }

        let source = panel.value_role(SOURCE, INPUT).unwrap();
        panel.click_role(SOURCE, INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&format!("{source}<unfinished"));
        panel.advance(0.4);
        panel.frame();
        panel.frame();
        let error = panel.app().ui.svg_source_editor.current.error.clone().unwrap();
        assert_eq!((panel.painted(&error).len(), noted(&panel)), (1, false), "the error takes the place of the notes: {error}");
        panel.advance(0.4);
        panel.frame();
        assert_eq!(told(&panel), 0, "the earlier announcement has expired");
        panel.click("Refresh");
        panel.frame();
        assert_eq!((noted(&panel), told(&panel)), (true, 1), "the refreshed source shows and announces the note");

        assert!(panel.app().session.set_active(0));
        panel.frame();
        panel.frame();
        assert!(!noted(&panel), "the other document has nothing to report");
        assert!(panel.app().session.set_active(1));
        panel.frame();
        panel.frame();
        assert!(noted(&panel), "the note is back with its document");

        panel.app().run("select.set", json!({"ids": [instance.0]})).unwrap();
        panel.app().run("edit.clear", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!noted(&panel), "the note goes with the symbol");
        panel.advance(0.4);
        panel.frame();
        assert_eq!(told(&panel), 0, "the note is gone");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(told(&panel), 1, "the returning note is announced");
        panel.advance(0.4);
        panel.frame();
        panel.click("Refresh");
        panel.frame();
        assert_eq!((noted(&panel), told(&panel)), (true, 0), "the same note is not announced again");
    }

    #[test]
    fn returning_to_a_parked_draft_announces_its_notes_again() {
        const SOURCE: &str = "SVG Source";
        const INPUT: Role = Role::MULTILINE_TEXT_INPUT;
        const NOTE: &str = "Repeated data attribute keys were written only once in SVG";
        let mut session = Session::new();
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        assert!(session.set_active(0));
        let mut app = VectorcraftApp::new(session, Default::default());
        let uid = app.session.active().unwrap().uid;
        let made = app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
        app.run("object.setPixelAligned", json!({"id": id.0, "on": true})).unwrap();
        let add_data = |app: &mut VectorcraftApp, value: &str| {
            app.session
                .edit("Add data", |doc, _| {
                    doc.node_mut(id).unwrap().edit_attrs(|attrs| attrs.data.push(("note".into(), value.into())));
                    Ok(())
                })
                .unwrap();
        };
        add_data(&mut app, "first");
        // Pixel alignment puts the edited path back where it was.
        stage_draft_for_test(&mut app, |source| source.replace("M10 10.5 L50 10.5", "M10 10.7 L50 10.7"));
        let typed = app.ui.svg_source_editor.current.draft.clone();
        add_data(&mut app, "second");
        prepare_for_save(&mut app, |_| Ok(())).unwrap();
        let editor = &app.ui.svg_source_editor;
        assert!(!editor.pending_for(uid));
        assert_ne!(editor.current.draft, editor.current.source);

        let told = |panel: &Panel| panel.statuses().iter().filter(|status| status.contains(NOTE)).count();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 360.0)).frame();
        assert_eq!(told(&panel), 1);
        assert_eq!(panel.value_role(SOURCE, INPUT).as_deref(), Some(typed.as_str()));

        assert!(panel.app().session.set_active(1));
        panel.frame();
        panel.advance(0.4);
        panel.frame();
        assert_eq!(told(&panel), 0);

        assert!(panel.app().session.set_active(0));
        panel.frame();
        assert_eq!(told(&panel), 1);
        assert_eq!(panel.value_role(SOURCE, INPUT).as_deref(), Some(typed.as_str()));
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
        panel.app().run("select.all", json!({})).unwrap();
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

    /// A draft that changes nothing stays in the panel when the document gets newer. The notes are about the
    /// newer document then, also when its source has the same text.
    #[test]
    fn a_draft_that_changed_nothing_gets_the_notes_of_the_newer_document() {
        const NOTE: &str = "Repeated data attribute keys were written only once in SVG";
        let mut app = crate::tests_labels::app();
        let made = app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
        app.run("object.setPixelAligned", json!({"id": id.0, "on": true})).unwrap();
        let add_data = |app: &mut VectorcraftApp, value: &str| {
            let edit = app.session.edit("Add data", |doc, _| {
                doc.node_mut(id).unwrap().edit_attrs(|attrs| attrs.data.push(("note".into(), value.into())));
                Ok(())
            });
            edit.unwrap();
        };
        add_data(&mut app, "first");
        // Pixel alignment puts the edited path back where it was.
        stage_draft_for_test(&mut app, |source| source.replace("M10 10.5 L50 10.5", "M10 10.7 L50 10.7"));
        let staged = app.ui.svg_source_editor.current.clone();
        assert!(staged.warnings.is_empty(), "{:?}", staged.warnings);
        add_data(&mut app, "second");
        prepare_for_save(&mut app, |_| Ok(())).unwrap();
        let current = &app.ui.svg_source_editor.current;
        assert_eq!((current.error.as_deref(), &current.draft), (None, &staged.draft));
        assert_eq!(current.warnings, [NOTE]);
    }

    #[test]
    fn switching_documents_keeps_a_draft_that_changed_nothing() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let first = app.session.active().unwrap().uid;
        let made = app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        app.run("object.setPixelAligned", json!({"id":made["id"],"on":true})).unwrap();
        // Pixel alignment puts the edited path back where it was.
        stage_draft_for_test(&mut app, |source| source.replace("M10 10.5 L50 10.5", "M10 10.7 L50 10.7"));
        let typed = app.ui.svg_source_editor.current.draft.clone();
        prepare_for_save(&mut app, |_| Ok(())).unwrap();
        let editor = &app.ui.svg_source_editor;
        assert!(editor.current.error.is_none() && !editor.dirty_for(first), "the apply changed nothing: {:?}", editor.current.error);
        assert_eq!(editor.current.draft, typed, "the panel keeps the text while the document is in front");

        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let second = app.session.active().unwrap().uid;
        app.ui.svg_source_editor.show_document(second, app.session.documents());
        assert!(!app.ui.svg_source_editor.dirty_for(first) && !app.ui.svg_source_editor.pending_for(first), "the kept text is not unsaved");
        app.ui.svg_source_editor.show_document(first, app.session.documents());
        assert_eq!(app.ui.svg_source_editor.current.draft, typed, "the text is back with its document");
    }

    #[test]
    fn restoring_base_svg_source_cancels_the_pending_edit_and_clears_its_error() {
        const SOURCE: &str = "SVG Source";
        const INPUT: Role = Role::MULTILINE_TEXT_INPUT;
        let mut session = Session::new();
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        let mut panel = Panel::new(VectorcraftApp::new(session, Default::default()), show);
        panel.room(egui::vec2(400.0, 360.0)).frame();
        let original = panel.value_role(SOURCE, INPUT).unwrap();
        let journal = panel.app().session.journal.len();

        panel.click_role(SOURCE, INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&format!("{original}<unfinished"));
        panel.advance(0.4);
        panel.frame();
        assert!(panel.app().ui.svg_source_editor.current.error.is_some());

        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&format!("{original}<!-- pending -->"));
        assert!(panel.app().ui.svg_source_editor.current.try_at.is_some());
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&original);
        {
            let editor = &panel.app().ui.svg_source_editor.current;
            assert!(editor.try_at.is_none() && editor.error.is_none());
        }
        panel.advance(0.4);
        panel.frame();
        assert_eq!(panel.app().session.journal.len(), journal);
    }

    #[test]
    fn replacing_a_closed_document_prunes_its_draft_even_with_the_same_count() {
        let mut session = Session::new();
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        let first = session.active().unwrap().uid;
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        let second = session.active().unwrap().uid;
        let mut editor = Editor::default();
        editor.show_document(first, session.documents());
        editor.current = Draft { key: Some((first, 1)), source: "source".into(), draft: "partial".into(), try_at: Some(0.3), ..Default::default() };
        editor.show_document(second, session.documents());
        assert_eq!(editor.parked.get(&first).map(|d| d.draft.as_str()), Some("partial"));
        assert!(session.close_document(0));
        session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
        editor.show_document(second, session.documents());
        assert!(!editor.parked.contains_key(&first));
    }

    #[test]
    fn svg_source_close_all_releases_a_clean_projection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        let key = app.session.active().map(|doc| (doc.uid, doc.revision)).unwrap();
        let mut draft = Draft::default();
        load(&mut app, &mut draft, key);
        assert!(!draft.source.is_empty());
        app.ui.svg_source_editor.current = draft;
        app.run("file.closeAll", json!({})).unwrap();
        assert!(app.session.documents().is_empty());
        assert!(app.ui.svg_source_editor.current.source.is_empty());
    }

    #[test]
    fn svg_source_save_applies_pending_draft_without_drawing_the_panel() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.prefs.background_save = false;
        let mut app = VectorcraftApp::new(
            session,
            crate::Services {
                write: Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
                ..Default::default()
            },
        );
        let dir = vectorcraft_testkit::TempDir::new("source-save");
        for (command, before, expected, valid, name) in [
            ("file.saveAs", "L50 10", "L70 10", true, "first.vectorcraft"),
            ("document.save", "L70 10", "L80 10", true, "second.vectorcraft"),
            ("file.saveAs", "L80 10", "L80 10", false, "invalid.vectorcraft"),
        ] {
            let original = app.run("document.svgSource", json!({})).unwrap();
            let source = original["source"].as_str().unwrap().to_owned();
            let key = app.session.active().map(|st| (st.uid, st.revision));
            let draft = if valid { source.replace(before, expected) } else { format!("{source}<unfinished") };
            let identity = original["identity"].as_str().unwrap().to_owned();
            app.ui.svg_source_editor.current = Draft { key, identity, source, draft, try_at: Some(0.3), ..Default::default() };
            if name == "first.vectorcraft" {
                app.run("select.none", json!({})).unwrap();
                assert_ne!(app.session.active().map(|st| (st.uid, st.revision)), key);
            }
            let path = dir.join(name);
            let result = app.run(command, json!({"path":path,"options":{}})).unwrap();
            let reopened = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
            assert!(vectorcraft_svg::source::project(&reopened).source.contains(expected), "{command} wrote the wrong geometry");
            assert_eq!(app.ui.svg_source_editor.current.error.is_none(), valid);
            let warned = crate::io::notes_of(&result).iter().any(|note| note.contains("SVG Source draft"));
            assert_eq!(warned, !valid, "{command}: {result}");
            if !valid {
                assert!(app.ui.status.contains("SVG Source draft"), "{}", app.ui.status);
                let resaved = app.run("document.save", json!({"path":path})).unwrap();
                assert!(crate::io::notes_of(&resaved).iter().any(|note| note.contains("SVG Source draft")), "{resaved}");
                assert!(app.ui.status.starts_with("Saved ") && app.ui.status.contains("SVG Source draft"), "{}", app.ui.status);
            }
        }
    }

    /// Saving during a dialog preview writes the pending SVG Source draft and the confirmed position of previewed art.
    #[test]
    fn document_save_applies_a_pending_svg_source_draft_after_canceling_a_dialog_preview() {
        let mut app = VectorcraftApp::new(
            Session::new(),
            crate::Services {
                write: Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
                ..Default::default()
            },
        );
        app.session.prefs.background_save = false;
        app.run("file.new", json!({"width": 120, "height": 100})).unwrap();
        app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 30, "width": 20, "height": 20})).unwrap();
        let target = vectorcraft_doc::NodeId(rect["id"].as_u64().unwrap());
        let bounds = |doc: &vectorcraft_doc::Document| doc.bounds_of(&[target], false).unwrap();
        let confirmed = bounds(&app.session.doc().unwrap().doc);
        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));

        app.session.begin_interaction("Move").unwrap();
        app.session.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        app.session.preview("object.move", &json!({"ids": [target.0], "dx": 30, "dy": 0})).unwrap();
        assert_ne!(bounds(&app.session.doc().unwrap().doc), confirmed);

        let dir = vectorcraft_testkit::TempDir::new("source-save-preview");
        let path = dir.join("drawing.vectorcraft");
        app.run("document.save", json!({"path": path})).unwrap();
        let written = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
        assert!(vectorcraft_svg::source::project(&written).source.contains("L70 10"));
        assert_eq!(bounds(&written), confirmed);
    }

    #[test]
    fn svg_source_save_retries_a_draft_after_unlocking() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        let path = app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
        app.run("object.lock", json!({"ids":[path["id"]]})).unwrap();

        let key = app.session.active().map(|st| (st.uid, st.revision)).unwrap();
        let mut draft = std::mem::take(&mut app.ui.svg_source_editor.current);
        apply_pending(&mut app, &mut draft, key);
        assert!(draft.error.as_deref().unwrap().contains("locked"));
        assert!(draft.try_at.is_none());
        app.ui.svg_source_editor.current = draft;

        app.run("object.unlockAll", json!({})).unwrap();
        let reply = app.run("document.save", json!({"pdfCompatible":false})).unwrap();
        let notes = crate::io::notes_of(&reply);
        assert!(notes.is_empty(), "{notes:?}");
        let bytes = vectorcraft_format::base64_decode(reply["dataBase64"].as_str().unwrap()).unwrap();
        let saved = vectorcraft_format::load(&bytes).unwrap();
        assert!(vectorcraft_svg::source::project(&saved).source.contains("L70 10"));
        assert!(!app.ui.svg_source_editor.dirty_for(key.0));
    }

    #[test]
    fn svg_source_save_rejects_bad_params_before_applying_draft() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
        let doc = app.session.active().unwrap();
        let (uid, revision) = (doc.uid, doc.revision);
        let journal = app.session.journal.len();
        let dir = vectorcraft_testkit::TempDir::new("source-bad-save");
        let path = dir.join("drawing.vectorcraft");

        for (id, bad) in [
            ("document.save", json!({"path":path,"unknownSaveKey":true})),
            ("document.save", json!({"path":path,"useRememberedOptions":"yes"})),
            ("document.save", json!({"path":path,"precision":99})),
            ("file.saveAs", json!({"path":path,"options":{"precision":99}})),
        ] {
            app.status("Previous status");
            let error = app.run(id, bad.clone()).unwrap_err();
            assert_ne!(app.ui.status, "Previous status", "{id} {error}");
            assert!(app.ui.status.contains("precision") || app.ui.status == error, "{}", app.ui.status);
            assert!(!path.exists());
            assert_eq!(app.session.active().unwrap().revision, revision, "{bad} applied the draft");
            assert_eq!(app.session.journal.len(), journal);
            assert!(app.ui.svg_source_editor.dirty_for(uid));
        }
        let reply = app.run("document.save", json!({"path":path,"pdfCompatible":false})).unwrap();
        assert!(crate::io::notes_of(&reply).is_empty(), "{reply}");
        let saved = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
        assert!(vectorcraft_svg::source::project(&saved).source.contains("L70 10"));
    }

    #[test]
    fn svg_source_save_checks_svg_options_before_applying_a_draft() {
        for command in ["document.save", "file.saveAs"] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width":120,"height":100})).unwrap();
            app.run("artboard.new", json!({"x":200,"y":0,"width":120,"height":100})).unwrap();
            app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
            app.session.prefs.background_save = false;
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string())));
            stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
            let doc = app.session.active().unwrap();
            let (uid, revision) = (doc.uid, doc.revision);
            let dir = vectorcraft_testkit::TempDir::new("source-svg-options");
            let path = dir.join("drawing.svg");
            for (options, message) in [
                (json!({"artboard":99}), "no artboard 99"),
                (json!({"decimals":99}), "decimal"),
                (json!({"artboards":[0,1]}), "Save writes one artboard"),
            ] {
                let error = app.run(command, json!({"path":path,"options":options})).unwrap_err();
                assert!(error.contains(message), "{error}");
                assert!(!path.exists());
                assert_eq!(app.session.active().unwrap().revision, revision);
                assert!(app.ui.svg_source_editor.dirty_for(uid));
            }
            app.run(command, json!({"path":path,"options":{"artboard":0}})).unwrap();
            let svg = std::fs::read_to_string(path).unwrap();
            let saved = vectorcraft_svg::import(&svg).unwrap();
            assert!(vectorcraft_svg::source::project(&saved).source.contains("L70 10"), "{svg}");
            assert!(!app.ui.svg_source_editor.dirty_for(uid));
        }
    }

    #[test]
    fn svg_source_save_checks_pdf_and_eps_options_before_applying_a_draft() {
        for (suffix, good, bad, message) in [
            ("pdf", json!({"useArtboards":false,"artboard":99}), json!({"useArtboards":true,"artboard":99}), "no artboard 99"),
            ("eps", json!({"artboard":0,"previewFormat":"none"}), json!({"selectedOnly":true}), "EPS Save writes all artwork"),
        ] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width":120,"height":100})).unwrap();
            app.run("path.create", json!({"d":"M10 10 L50 20"})).unwrap();
            stage_draft_for_test(&mut app, |source| source.replace("L50 20", "L70 30"));
            let doc = app.session.active().unwrap();
            let (uid, revision) = (doc.uid, doc.revision);
            let dir = vectorcraft_testkit::TempDir::new("source-save-options");
            let path = dir.join(format!("drawing.{suffix}"));
            for (options, expected) in [(json!({"artboard":99}), "no artboard 99"), (bad, message)] {
                let error = app.run("document.save", json!({"path":path,"options":options})).unwrap_err();
                assert!(error.contains(expected), "{error}");
                assert!(!path.exists());
                assert_eq!(app.session.active().unwrap().revision, revision);
                assert!(app.ui.svg_source_editor.dirty_for(uid));
            }
            let reply = app.run("document.save", json!({"path":path,"options":good})).unwrap();
            assert!(reply["bytes"].as_u64().is_some_and(|n| n > 0), "{reply}");
            let source = app.run("document.svgSource", json!({})).unwrap();
            assert!(source["source"].as_str().unwrap().contains("L70 30"));
            assert!(!app.ui.svg_source_editor.dirty_for(uid));
        }
    }

    fn check_svg_source_save_preflight(suffix: &str, invalid: serde_json::Value, valid: serde_json::Value, message: &str) {
        let mut session = Session::new();
        session.prefs.background_save = false;
        let mut app = VectorcraftApp::new(
            session,
            crate::Services {
                write: Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
                ..Default::default()
            },
        );
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        app.run("path.create", json!({"d":"M10 10 L50 20"})).unwrap();
        stage_draft_for_test(&mut app, |source| source.replace("L50 20", "L70 30"));
        let before = app.run("document.svgSource", json!({})).unwrap();
        let uid = before["uid"].as_u64().unwrap();
        let dir = vectorcraft_testkit::TempDir::new("svg-source-preflight");
        let path = dir.join(format!("drawing.{suffix}"));
        let save = if suffix == "ait" { "file.saveAsTemplate" } else { "document.save" };

        let error = app.run(save, json!({"path":path,"options":invalid})).unwrap_err();
        assert!(error.contains(message), "{error}");
        assert!(!path.exists());
        assert!(app.ui.svg_source_editor.dirty_for(uid));
        assert_eq!(app.run("document.svgSource", json!({})).unwrap(), before);

        app.run(save, json!({"path":path,"options":valid})).unwrap();
        assert!(path.is_file());
        assert!(!app.ui.svg_source_editor.dirty_for(uid));
        assert!(app.run("document.svgSource", json!({})).unwrap()["source"].as_str().unwrap().contains("L70 30"));
    }

    #[test]
    fn svg_source_checks_pdf_flattener_before_applying_a_draft() {
        for use_artboards in [false, true] {
            for (version, balance) in [("1.3", 80), ("1.4", 101)] {
                check_svg_source_save_preflight(
                    "pdf",
                    json!({"useArtboards":use_artboards,"standard":"none","compatibility":"1.3","preserveEditing":false,"createLayers":false,"flattener":{"balance":101}}),
                    json!({"useArtboards":use_artboards,"standard":"none","compatibility":version,"preserveEditing":false,"createLayers":false,"flattener":{"balance":balance}}),
                    "balance must be between 0 and 100",
                );
            }
        }
    }

    #[test]
    fn svg_source_checks_ai_native_options_before_applying_a_draft() {
        for suffix in ["ai", "ait"] {
            for compatible in [true, false] {
                check_svg_source_save_preflight(
                    suffix,
                    json!({"pdfCompatible":compatible,"embedProfiles":"yes"}),
                    json!({"pdfCompatible":compatible,"embedProfiles":true,"version":"ignored","preview":"ignored","precision":"ignored"}),
                    "invalid type",
                );
            }
        }
    }

    #[test]
    fn svg_source_save_keeps_the_draft_on_non_pdf_ai_artboard_errors() {
        for (suffix, label) in [("ai", ".ai"), ("ait", ".ait template")] {
            check_svg_source_save_preflight(
                suffix,
                json!({"pdfCompatible":false,"artboard":"2"}),
                json!({"pdfCompatible":false,"artboard":0}),
                &format!("non-PDF-compatible {label} options: invalid type"),
            );
        }
    }

    #[test]
    fn svg_source_checks_legacy_ai_options_before_applying_a_draft() {
        check_svg_source_save_preflight(
            "ai",
            json!({"aiVersion":"7","hiddenObjects":"invalid"}),
            json!({"aiVersion":"7","hiddenObjects":"omit"}),
            "hiddenObjects",
        );
    }

    #[test]
    fn svg_source_direct_save_updates_status_after_a_corrected_draft() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("source-save-status");
        let path = dir.join("drawing.vectorcraft");
        stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
        app.run("document.save", json!({"path":path,"pdfCompatible":false})).unwrap();
        assert!(app.ui.status.contains("SVG Source draft"));
        assert!(app.ui.status_notes.is_some());

        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
        app.run("document.save", json!({"path":path,"pdfCompatible":false})).unwrap();
        assert_eq!(app.ui.status, format!("Saved {}", path.display()));
        assert!(app.ui.status_notes.is_none());
        let saved = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
        assert!(vectorcraft_svg::source::project(&saved).source.contains("L70 10"));

        let bad_path = dir.join("directory.vectorcraft");
        std::fs::create_dir(&bad_path).unwrap();
        assert!(app.run("document.save", json!({"path":bad_path,"pdfCompatible":false})).is_err());
        assert!(!app.ui.status.starts_with("Saved "), "{}", app.ui.status);
        app.status("Previous status");
        let template = dir.join("copy.vctemplate");
        app.run("document.save", json!({"path":template,"pdfCompatible":false})).unwrap();
        assert!(template.exists());
        assert_eq!(app.ui.status, "Previous status");
    }

    #[test]
    fn svg_source_rejects_a_draft_whose_result_would_outgrow_the_editor() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let long_path = format!("M1000000.25 1000000.25 {}", "h1 v1 h-1 v-1 ".repeat(12_500));
        stage_draft_for_test(&mut app, |source| source.replace("M10 10 L50 10", &long_path));
        let key = app.session.active().map(|st| (st.uid, st.revision)).unwrap();
        let journal = app.session.journal.len();
        let mut editor = std::mem::take(&mut app.ui.svg_source_editor.current);
        let (source, draft) = (editor.source.clone(), editor.draft.clone());
        assert!(draft.len() < vectorcraft_svg::source::MAX_BYTES);
        apply_pending(&mut app, &mut editor, key);
        assert_eq!(app.session.active().unwrap().revision, key.1);
        assert_eq!(app.session.journal.len(), journal);
        assert_eq!((editor.source.as_str(), editor.draft.as_str()), (source.as_str(), draft.as_str()));
        assert!(editor.dirty());
        assert!(editor.error.as_deref().unwrap().contains("1 MiB"));

        editor.draft = source.replace("L50 10", "L70 10");
        apply_pending(&mut app, &mut editor, key);
        assert!(editor.source.contains("L70 10"));
        assert!(!editor.dirty());
        assert!(editor.error.is_none());
    }

    #[test]
    fn svg_source_byte_save_warns_about_omitted_draft() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));

        let reply = app.run("document.save", json!({"pdfCompatible":false})).unwrap();
        assert!(reply["dataBase64"].as_str().is_some_and(|bytes| !bytes.is_empty()), "{reply}");
        assert!(reply["name"].is_string() && reply["path"].is_null());
        let notes = crate::io::notes_of(&reply);
        assert!(notes.first().is_some_and(|note| note.contains("SVG Source draft")), "{notes:?}");
        assert_eq!(app.ui.status, notes.join("; "));
        assert!(app.ui.svg_source_editor.current.error.is_some());
        assert!(app.session.active().unwrap().path.is_none());
    }

    #[test]
    fn svg_source_save_retry_clears_only_its_previous_draft_warning() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width":120,"height":100})).unwrap();
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("source-save-retry");
        let template = dir.join("copy.vctemplate");
        let bytes = json!({"pdfCompatible":false});
        let to_template = json!({"path":template,"pdfCompatible":false});

        for (retry, expected, before, after) in
            [(&bytes, "", "L50 10", "L60 10"), (&to_template, "", "L60 10", "L70 10"), (&bytes, "Unrelated status", "L70 10", "L80 10")]
        {
            stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            let omitted = app.run("document.save", bytes.clone()).unwrap();
            assert!(omitted["path"].is_null());
            assert!(app.ui.status.contains("SVG Source draft"));

            stage_draft_for_test(&mut app, |source| source.replace(before, after));
            if !expected.is_empty() {
                app.status(expected);
            }
            let reply = app.run("document.save", retry.clone()).unwrap();
            assert!(crate::io::notes_of(&reply).is_empty(), "{reply}");
            assert_eq!(app.ui.status, expected);
            assert!(app.run("document.svgSource", json!({})).unwrap()["source"].as_str().unwrap().contains(after));
            if retry["path"].is_null() {
                assert!(reply["path"].is_null());
            } else {
                assert_eq!(reply["format"], "template");
                assert!(template.exists());
            }
        }
    }

    #[test]
    fn svg_source_background_save_warns_when_history_makes_a_draft_stale() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        let path = json!({"d":"M10 10 L50 10"});
        session.execute("path.create", &path).unwrap();
        session.prefs.background_save = true;
        let mut app = VectorcraftApp::new(
            session,
            crate::Services {
                write_shared: Some(std::sync::Arc::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
                ..Default::default()
            },
        );
        crate::tests::background::threaded(&mut app);
        let key = app.session.active().map(|st| (st.uid, st.revision));
        let mut editor = Draft::default();
        load(&mut app, &mut editor, key.unwrap());
        editor.draft = editor.source.replace("L50 10", "L70 10");
        editor.try_at = Some(0.3);
        app.ui.svg_source_editor.current = editor;
        app.run("edit.undo", json!({})).unwrap();
        app.run("path.create", path).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("source-save-background");
        let file = dir.join("original.vectorcraft");
        let reply = app.run("file.saveAs", json!({"path":file,"options":{}})).unwrap();
        assert_eq!(reply["background"], true);
        assert!(crate::io::notes_of(&reply).iter().any(|note| note.contains("SVG Source draft")), "{reply}");
        crate::background::wait_all(&mut app);
        assert!(app.ui.status.contains("SVG Source draft"), "{}", app.ui.status);
        assert!(app.ui.svg_source_editor.current.error.as_deref().unwrap().contains("Refresh SVG Source"));
        let reopened = vectorcraft_format::load(&std::fs::read(file).unwrap()).unwrap();
        assert!(vectorcraft_svg::source::project(&reopened).source.contains("L50 10"));
    }
}
