//! Native placement must keep the composite fonts its editable art uses, without changing the destination's meanings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_doc::{CompositeFont, Document, Node, NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_testkit::TempDir;
use vectorcraft_text::FontDb;

struct FontContext {
    fonts: Vec<CompositeFont>,
    _lock: MutexGuard<'static, ()>,
}

impl FontContext {
    fn hold() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let db = FontDb::global();
        assert!(db.face("Source Sans 3", "Regular").is_some(), "CONTROL: the bundled test face is available");
        Self { fonts: registered_fonts(), _lock: lock }
    }
}

impl Drop for FontContext {
    fn drop(&mut self) {
        let db = FontDb::global();
        for name in db.composite_font_names() {
            if CompositeFont::named(&self.fonts, &name).is_none() {
                db.remove_composite_font(&name);
            }
        }
        for font in &self.fonts {
            db.set_composite_font(font);
        }
    }
}

fn registered_fonts() -> Vec<CompositeFont> {
    let db = FontDb::global();
    db.composite_font_names().iter().map(|name| (*db.composite_font(name).unwrap()).clone()).collect()
}

fn document(session: &Session) -> &Document {
    &session.doc().expect("CONTROL: an active document").doc
}

fn destination(fonts: &[CompositeFont]) -> Session {
    let mut session = Session::new();
    session.add_document(Document::new(100.0, 80.0), None);
    session.execute("type.compositeFonts.set", &json!({"fonts": fonts})).unwrap();
    session
}

fn font_document(font: &CompositeFont) -> Document {
    let unused = CompositeFont::new(format!("{} Unused", font.name), "Source Sans 3", "Regular");
    let mut session = destination(&[font.clone(), unused]);
    session.execute("text.create", &json!({"x": 4, "y": 16, "text": "Ab", "font": font.name})).unwrap();
    let doc = document(&session).clone();
    // Leave the fixture's name cold through an ordinary public edit, not a registry injection.
    session.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    doc
}

fn write_native(path: &Path, source: &Document) -> Document {
    let options = vectorcraft_format::SaveOptions { include_linked: true, precision: None, ..Default::default() };
    let bytes = vectorcraft_format::save_with(source, &options).unwrap();
    std::fs::write(path, &bytes).unwrap();
    let loaded = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(loaded.composite_fonts, source.composite_fonts, "CONTROL: native fixture keeps its definitions");
    loaded
}

fn place(session: &mut Session, path: &Path, linked: bool) -> NodeId {
    let reply = session.execute("file.place", &json!({"path": path, "link": linked, "at": [30, 25]})).unwrap();
    assert_eq!(reply["linked"], linked, "CONTROL: the intended public placement route");
    let id = NodeId(reply["ids"][0].as_u64().unwrap());
    if linked {
        session.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    }
    id
}

fn placed_family(session: &Session, id: NodeId) -> String {
    let root = document(session).node(id).unwrap();
    let mut families = Vec::new();
    root.walk(&mut |node| {
        if let NodeKind::Text(text) = &node.kind {
            families.extend(text.runs.iter().filter(|run| run.text == "Ab").map(|run| run.style.font_family.clone()));
        }
    });
    assert_eq!(families.len(), 1, "CONTROL: the one source lettering run remains editable");
    families.pop().unwrap()
}

fn kept_text(session: &mut Session, font: &CompositeFont) -> (NodeId, Node) {
    let reply = session.execute("text.create", &json!({"x": 2, "y": 12, "text": "Destination", "font": font.name})).unwrap();
    let id = NodeId(reply["id"].as_u64().unwrap());
    (id, document(session).node(id).unwrap().clone())
}

#[test]
fn native_composite_meanings_survive_editable_and_embedded_placement() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite");
    let path = dir.join("lettering.vectorcraft");
    let incoming = CompositeFont::new("NativeAdoptionLettering", "Source Sans 3", "Regular");
    write_native(&path, &font_document(&incoming));
    for linked in [false, true] {
        // No definition, an exact-name equal definition, and an exact-name conflicting definition.
        for state in 0..3 {
            let mut existing = incoming.clone();
            if state == 2 {
                existing.parts.roman.size = 125.0;
            }
            let mut fonts = Vec::new();
            if state == 1 {
                fonts.push(CompositeFont { name: "NativeAdoptionEquivalentOtherName".into(), ..incoming.clone() });
            }
            if state != 0 {
                fonts.push(existing.clone());
            }
            let mut session = destination(&fonts);
            let kept = (state != 0).then(|| kept_text(&mut session, &existing));
            let id = place(&mut session, &path, linked);
            let name = placed_family(&session, id);
            let imported = CompositeFont::named(&document(&session).composite_fonts, &name)
                .expect("REGRESSION: editable native art must retain the meaning of its named composite font");
            assert_eq!((&imported.parts, &imported.custom), (&incoming.parts, &incoming.custom));
            assert_eq!(CompositeFont::same_name(&name, &incoming.name), state != 2);
            assert_eq!(document(&session).composite_fonts.len(), if state == 0 { 1 } else { 2 });
            if let Some((id, art)) = kept {
                assert_eq!(document(&session).node(id), Some(&art));
                assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &existing.name), Some(&existing));
            }
        }
    }
}

#[test]
fn native_composite_alias_is_reused_without_changing_destination_art() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-repeat");
    let path = dir.join("lettering.vectorcraft");
    let incoming = CompositeFont::new("NativeAdoptionRepeated", "Source Sans 3", "Regular");
    write_native(&path, &font_document(&incoming));
    for linked in [false, true] {
        let mut existing = incoming.clone();
        existing.parts.roman.size = 125.0;
        let mut session = destination(std::slice::from_ref(&existing));
        let (kept_id, kept_art) = kept_text(&mut session, &existing);
        let first = place(&mut session, &path, linked);
        let alias = placed_family(&session, first);
        assert!(!CompositeFont::same_name(&alias, &incoming.name), "a real conflict requires an alias");
        let first_definition = CompositeFont::named(&document(&session).composite_fonts, &alias).unwrap().clone();
        let count = document(&session).composite_fonts.len();
        let second = place(&mut session, &path, linked);
        assert_eq!(placed_family(&session, second), alias, "repeated art reuses the same meaning, without assuming alias spelling");
        assert_eq!(document(&session).composite_fonts.len(), count);
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &alias), Some(&first_definition));
        assert_eq!(document(&session).node(kept_id), Some(&kept_art));
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &existing.name), Some(&existing));
    }
}

fn snapshot(session: &Session) -> Value {
    let state = session.doc().unwrap();
    json!({"document": &*state.doc, "selection": state.selection,
        "undo": state.history.undo.len(), "redo": state.history.redo.len(),
        "journal": session.journal.iter().cloned().collect::<Vec<_>>(),
        "journalFirst": session.journal.first_kept(), "journalHeld": session.journal.held()})
}

fn plain_text(session: &Session, id: NodeId) -> String {
    let NodeKind::Text(text) = &document(session).node(id).unwrap().kind else {
        panic!("CONTROL: the live text object remains");
    };
    text.plain_text()
}

fn select_type_range(session: &mut Session, id: NodeId) -> (vectorcraft_engine::ViewInfo, Value) {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let view = vectorcraft_engine::ViewInfo::default();
    session.select_tool("type", view).unwrap();
    let bounds = document(session).bounds_of(&[id], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, bounds.x1 - 1.0, bounds.center().y), view).unwrap();
    }
    session.tool_key(ToolKey::Home, Mods::default(), view).unwrap();
    for _ in 0..2 {
        session.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view).unwrap();
    }
    let options = session.tool_options();
    assert_eq!(options["editing"], id.0);
    assert_eq!((options["start"].clone(), options["end"].clone()), (json!(0), json!(2)));
    assert_eq!(options["typing"], false, "CONTROL: a real selected range, with no pending typing");
    assert!(!session.in_interaction());
    (view, options)
}

#[test]
fn native_composite_limit_errors_are_atomic_for_place_embed_and_async_replace() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-limit");
    let path = dir.join("one-more-font.vectorcraft");
    let incoming = CompositeFont::new("NativeAdoptionOneMore", "Source Sans 3", "Regular");
    write_native(&path, &font_document(&incoming));
    let full: Vec<_> = (0..vectorcraft_doc::text::COMPOSITE_FONTS_MAX)
        .map(|i| CompositeFont::new(format!("NativeAdoptionHeld{i}"), "Source Sans 3", "Regular"))
        .collect();
    for linked in [false, true] {
        let mut session = destination(&full);
        let command;
        let params;
        if linked {
            let placed = session.execute("file.place", &json!({"path": path, "link": true})).unwrap();
            assert_eq!(placed["linked"], true);
            command = "links.embed";
            params = json!({"ids": placed["ids"]});
        } else {
            command = "file.place";
            params = json!({"path": path, "link": false});
        }
        let before = snapshot(&session);
        let registry = registered_fonts();
        let error = session.execute(command, &params).expect_err("REGRESSION: the prospective document exceeds its real composite-font cap");
        assert!(error.to_string().contains("256") && error.to_string().contains("composite"), "the intended cap error: {error}");
        assert_eq!(snapshot(&session), before, "failed adoption preserves art, resources, selection, history and journal");
        assert_eq!(registered_fonts(), registry);
    }
    // The public async handoff must not leave its provisional reselection behind on this new failure.
    let mut session = destination(&full);
    let a = session.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap()["id"].clone();
    let b = NodeId(
        session.execute("text.create", &json!({"x": 40, "y": 50, "text": "Bravo", "font": "Source Sans 3", "size": 20})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    session.execute("select.set", &json!({"ids": [a]})).unwrap();
    let read = session.prepare_place(&json!({"path": path, "link": false, "replace": true})).unwrap().read().unwrap();
    let (view, options) = select_type_range(&mut session, b);
    let before = snapshot(&session);
    let error = session.place_read(read).expect_err("CONTROL: prepared bytes reach the same prospective-font cap");
    assert!(error.to_string().contains("256") && error.to_string().contains("composite"));
    assert_eq!(snapshot(&session), before, "failed completion restores the later selection and original replay journal");
    assert_eq!(session.tool_id(), "type");
    assert_eq!(session.tool_options(), options, "provisional reselection must not end the actual Type range/caret");
    assert!(session.tool_wants_text());
    session.tool_text("Z", view).unwrap();
    assert_eq!(plain_text(&session, b), "Zavo", "next typing still replaces the selected Br range");
    session.tool_text("!", view).unwrap();
    assert_eq!(plain_text(&session, b), "Z!avo", "continued typing uses the retained new caret");
    session.keep_typing().unwrap();
    assert_eq!(plain_text(&session, b), "Z!avo");
}

#[test]
fn native_composite_import_is_independent_of_unrelated_lent_font_names() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-loan");
    let path = dir.join("lettering.vectorcraft");
    let part = "NativeAdoptionMissingPhysicalFace";
    let incoming = CompositeFont::new("NativeAdoptionWithMissingFace", part, "Regular");
    write_native(&path, &font_document(&incoming));
    let mut session = destination(&[]);
    let foreign = CompositeFont::new(part, "Source Sans 3", "Regular");
    let db = FontDb::global();
    let _loan = db.lend_document_composite_fonts(std::slice::from_ref(&foreign));
    assert_eq!(*db.composite_font(part).unwrap(), foreign, "CONTROL: another drawn document lends that name on this thread");
    let id = place(&mut session, &path, false);
    let name = placed_family(&session, id);
    let imported = CompositeFont::named(&document(&session).composite_fonts, &name).unwrap();
    assert_eq!((&imported.parts, &imported.custom), (&incoming.parts, &incoming.custom));
    assert!(CompositeFont::named(&document(&session).composite_fonts, part).is_none(), "the unrelated loan is not adopted");
    assert_eq!(*db.composite_font(part).unwrap(), foreign, "the caller's loan remains intact");
}

fn outline_paths(session: &Session, reply: &Value) -> Vec<vectorcraft_geom::PathData> {
    let mut paths = Vec::new();
    for id in reply["ids"].as_array().unwrap() {
        document(session).node(NodeId(id.as_u64().unwrap())).unwrap().walk(&mut |node| {
            if let NodeKind::Path { path, .. } = &node.kind {
                paths.push(path.clone());
            }
        });
    }
    assert!(!paths.is_empty(), "CONTROL: real source lettering produced outlines");
    paths
}

#[test]
fn native_composite_fonts_reach_later_batch_outline_steps() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-batch");
    let path = dir.join("scaled-lettering.vectorcraft");
    let mut incoming = CompositeFont::new("NativeAdoptionBatch", "Source Sans 3", "Regular");
    incoming.parts.roman.size = 125.0;
    let source = write_native(&path, &font_document(&incoming));
    let mut text = None;
    source.layers[0].walk(&mut |node| {
        if let NodeKind::Text(value) = &node.kind {
            text = Some((**value).clone());
        }
    });
    let text = text.unwrap();
    let db = FontDb::global();
    let intended = {
        let _loan = db.lend_document_composite_fonts(std::slice::from_ref(&incoming));
        vectorcraft_text::layout(db, &text)
    };
    let fallback = {
        let _loan = db.lend_document_composite_fonts(&[]);
        vectorcraft_text::layout(db, &text)
    };
    assert!((intended.bounds.width() - fallback.bounds.width()).abs() > 0.1, "CONTROL: this source distinguishes intended and fallback glyphs");
    let mut old = incoming.clone();
    old.parts.roman.size = 100.0;
    let mut batch = destination(std::slice::from_ref(&old));
    let (kept_id, kept_art) = kept_text(&mut batch, &old);
    let reply = batch
        .execute(
            "command.batch",
            &json!({"commands": [
                {"command": "file.place", "params": {"path": path, "link": false, "at": [30,25]}},
                {"command": "type.createOutlines", "params": {}}
            ]}),
        )
        .unwrap();
    let actual = outline_paths(&batch, &reply["results"][1]);
    let imported = document(&batch)
        .composite_fonts
        .iter()
        .find(|font| font.parts == incoming.parts && font.custom == incoming.custom)
        .expect("CONTROL: this batch adopted the distinct 125% meaning");
    assert!(!CompositeFont::same_name(&imported.name, &old.name));
    assert_eq!(document(&batch).node(kept_id), Some(&kept_art));
    assert_eq!(CompositeFont::named(&document(&batch).composite_fonts, &old.name), Some(&old));
    // Run the ordinary control only after the cold batch, so it cannot prewarm the imported alias.
    let mut ordinary = destination(std::slice::from_ref(&old));
    place(&mut ordinary, &path, false);
    let reply = ordinary.execute("type.createOutlines", &json!({})).unwrap();
    assert_eq!(actual, outline_paths(&ordinary, &reply), "batch layout must see the imported meaning before top-level synchronization");
}

fn menu_has(reply: &Value, name: &str) -> bool {
    reply["families"].as_array().unwrap().iter().any(|family| family.as_str().is_some_and(|f| f.eq_ignore_ascii_case(name)))
}

#[test]
fn native_composite_preview_fonts_follow_cancel_replacement_commit_and_undo() {
    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-preview");
    let path = dir.join("lettering.vectorcraft");
    let incoming = CompositeFont::new("NativeAdoptionPreview", "Source Sans 3", "Regular");
    write_native(&path, &font_document(&incoming));
    let held = CompositeFont::new("NativeAdoptionPreviewHeld", "Source Sans 3", "Regular");
    for boundary in 0..3 {
        let mut session = destination(std::slice::from_ref(&held));
        let before = document(&session).clone();
        let registry = registered_fonts();
        assert!(!menu_has(&session.execute("text.fontList", &json!({})).unwrap(), &incoming.name));
        session.begin_interaction("Preview native lettering").unwrap();
        session
            .preview(
                "command.batch",
                &json!({"commands": [
                    {"command": "file.place", "params": {"path": path, "link": false}}
                ]}),
            )
            .unwrap();
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &incoming.name), Some(&incoming));
        assert_eq!(*FontDb::global().composite_font(&incoming.name).unwrap(), incoming);
        match boundary {
            0 => {
                session.cancel_interaction().unwrap();
                assert_eq!(registered_fonts(), registry, "cancel restores the registry before another command can hide a leak");
            }
            1 => {
                let next = session.preview("text.fontList", &json!({})).unwrap();
                assert!(!menu_has(&next, &incoming.name), "the first consumer after replacing a preview must not see its old font");
                assert_eq!(registered_fonts(), registry);
                session.cancel_interaction().unwrap();
            }
            _ => {
                session.commit_interaction().unwrap();
                assert_eq!(*FontDb::global().composite_font(&incoming.name).unwrap(), incoming, "commit keeps the imported meaning");
                session.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(registered_fonts(), registry, "Undo restores the pre-preview font meanings");
            }
        }
        assert_eq!(document(&session), &before);
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &held.name), Some(&held));
    }
}

#[test]
fn native_composite_alias_forced_symbol_copy_keeps_all_symbol_options() {
    use vectorcraft_engine::cmd::clipboard::Clipboard;

    let _context = FontContext::hold();
    let dir = TempDir::new("native-composite-symbol");
    let path = dir.join("symbol-lettering.vectorcraft");
    let incoming = CompositeFont::new("NativeAdoptionSymbolFont", "Source Sans 3", "Regular");
    let mut builder = Session::new();
    builder.add_document(font_document(&incoming), None);
    let mut text_id = None;
    document(&builder).layers[0].walk(&mut |node| {
        if matches!(&node.kind, NodeKind::Text(_)) {
            assert!(text_id.replace(node.id).is_none(), "CONTROL: exactly one source lettering object");
        }
    });
    let symbol = "NativeAdoptionLetteringSymbol";
    builder
        .execute(
            "symbol.new",
            &json!({
                "name": symbol, "ids": [text_id.unwrap().0], "registration": 0, "exportType": "graphic",
                "nineSlice": true, "nineSliceGuides": [0.2, 0.3, 0.25, 0.15], "alignToPixelGrid": true
            }),
        )
        .unwrap();
    let source = write_native(&path, document(&builder));
    let options = Clipboard::from_document(&source).symbol_options.get(symbol).unwrap().clone();
    assert!(options.size.is_some(), "CONTROL: the real symbol constructor recorded its natural size");
    assert_eq!(options.registration, vectorcraft_doc::SymbolRegistration(0));
    assert_eq!(options.export_type, vectorcraft_doc::SymbolExportType::Graphic);
    assert_eq!(options.nine_slice, vectorcraft_doc::SymbolNineSlice::new(0.2, 0.3, 0.25, 0.15));
    assert!(options.pixel_aligned);

    for linked in [false, true] {
        let mut target = source.clone();
        let index = target.composite_fonts.iter().position(|font| CompositeFont::same_name(&font.name, &incoming.name)).unwrap();
        target.composite_fonts[index].parts.roman.size = 125.0;
        let held_font = target.composite_fonts[index].clone();
        assert_eq!(target.symbols, source.symbols, "CONTROL: identical symbol names and art before only the font meaning changes");
        let mut session = Session::new();
        session.add_document(target, None);
        let before = document(&session).clone();
        let held_options = Clipboard::from_document(&before).symbol_options.get(symbol).unwrap().clone();
        assert_eq!(held_options, options, "CONTROL: options also match; the font alias alone must force the new copy");

        let id = place(&mut session, &path, linked);
        let mut used_symbols = Vec::new();
        document(&session).node(id).unwrap().walk(&mut |node| {
            if let NodeKind::SymbolInstance { symbol, .. } = &node.kind {
                used_symbols.push(symbol.clone());
            }
        });
        assert_eq!(used_symbols.len(), 1);
        let copied_name = &used_symbols[0];
        assert_ne!(copied_name.as_str(), symbol, "the import must not reuse art whose same family name has a different meaning here");
        let copied = document(&session).symbols.iter().find(|definition| &definition.name == copied_name).unwrap();
        let mut families = Vec::new();
        copied.art.walk(&mut |node| {
            if let NodeKind::Text(text) = &node.kind {
                families.extend(text.runs.iter().filter(|run| run.text == "Ab").map(|run| run.style.font_family.clone()));
            }
        });
        assert_eq!(families.len(), 1);
        assert!(!CompositeFont::same_name(&families[0], &incoming.name));
        let adopted = CompositeFont::named(&document(&session).composite_fonts, &families[0]).unwrap();
        assert_eq!((&adopted.parts, &adopted.custom), (&incoming.parts, &incoming.custom));
        let after = Clipboard::from_document(document(&session));
        assert_eq!(after.symbol_options.get(copied_name), Some(&options), "the alias-forced copy preserves all five option fields");
        assert_eq!(after.symbol_options.get(symbol), Some(&held_options));
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &incoming.name), Some(&held_font));
        assert_eq!(
            document(&session).symbols.iter().find(|definition| definition.name == symbol),
            before.symbols.iter().find(|definition| definition.name == symbol)
        );
        for layer in &before.layers {
            for child in layer.children().unwrap() {
                assert_eq!(document(&session).node(child.id), Some(child.as_ref()), "existing destination art remains exact");
            }
        }
        assert_eq!(document(&session).symbols.len(), before.symbols.len() + 1);
    }
}
