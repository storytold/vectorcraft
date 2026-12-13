use crate::{
    VectorcraftApp,
    file_asks::{self, Owner},
};
use craft::host::PickRequest;
use craft::theme::variant::Tone;
use craft::ui::contract::{Politeness, Show as _};
use craft::ui::notices::{Notice, NoticeLayout};
use vectorcraft_engine::font_export::{KEY, collect, export};

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Studio {
    #[serde(skip)]
    pub open: bool,
    #[serde(skip)]
    uid: Option<u64>,
    #[serde(skip)]
    saved: Option<serde_json::Value>,
    #[serde(skip)]
    revision: u64,
    family: String,
    sequence: String,
    pairs: String,
    sample: String,
    baseline: Option<u16>,
    #[serde(skip)]
    error: String,
    #[serde(skip)]
    preview: Option<std::sync::Arc<egui::ColorImage>>,
    #[serde(skip)]
    mapped: String,
}

fn proof(bytes: &[u8], sample: &str) -> Result<egui::ColorImage, String> {
    let image = vectorcraft_engine::font_export::proof(bytes, sample)?;
    Ok(egui::ColorImage::from_rgba_premultiplied([image.width() as usize, image.height() as usize], image.data()))
}

impl Studio {
    fn store(&self, session: &mut vectorcraft_engine::Session) -> Result<(), String> {
        let mut value = serde_json::to_value(self).map_err(|e| e.to_string())?;
        value["baseline"] = self.baseline.unwrap_or(800).into();
        session.execute("document.setFontSettings", &value).map(|_| ()).map_err(|e| match e {
            vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
            other => other.to_string(),
        })
    }

    fn build(&mut self, app: &mut VectorcraftApp, ext: &str) -> Result<(), String> {
        let doc = &app.session.active().ok_or("Open a document first.")?.doc;
        let letters = collect(doc, &self.sequence, self.baseline.unwrap_or(800))?;
        vectorcraft_engine::font_export::validate(&letters, &self.family, &self.pairs)?;
        self.mapped = letters.keys().take(80).collect();
        if ext.is_empty() {
            let bytes = export(&letters, &self.family, &self.pairs, "ttf")?;
            self.preview = Some(proof(&bytes, if self.sample.is_empty() { &self.mapped } else { &self.sample })?.into());
            return Ok(());
        }
        let request = PickRequest::save("font").file_name(format!("{}-Regular.{ext}", self.family.trim())).filter("Font", &[ext]);
        if app.files_host().files().browser_saves() {
            let bytes = export(&letters, &self.family, &self.pairs, ext)?;
            file_asks::save(app, request, bytes, Owner::Document, |_, _| Ok(serde_json::Value::Null));
        } else {
            let mut params = serde_json::json!({"format":ext,"family":self.family,"sequence":self.sequence,"baseline":self.baseline.unwrap_or(800),"pairs":self.pairs});
            let revision = app.session.active().map(|st| st.revision);
            file_asks::ask(app, request, Owner::Document, move |app, picked| {
                let Some(path) = picked.first_path() else { return Ok(serde_json::Value::Null) };
                if app.session.active().map(|st| st.revision) != revision {
                    return Err("The document changed. Export the font again.".into());
                }
                params["path"] = path.to_str().ok_or("Choose a Unicode file name.")?.into();
                app.run("document.exportFont", params)
            });
        }
        Ok(())
    }
}

pub(crate) fn show(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if !app.ui.font_drafts.is_empty() {
        app.ui.font_drafts.retain(|uid, _| app.session.documents().iter().any(|doc| doc.uid == *uid));
    }
    if !app.ui.font_studio.as_ref().is_some_and(|s| s.open) {
        return;
    }
    let Some(mut s) = app.ui.font_studio.take() else { return };
    let Some(st) = app.session.active() else { return };
    if s.uid != Some(st.uid) {
        if let Some(uid) = s.uid
            && app.session.documents().iter().any(|doc| doc.uid == uid)
        {
            s.preview = None;
            app.ui.font_drafts.insert(uid, s);
        }
        s = app.ui.font_drafts.remove(&st.uid).unwrap_or_default();
    }
    let saved = st.doc.unknown.get(KEY);
    if s.uid != Some(st.uid) || saved != s.saved.as_ref() {
        s = saved.cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        s.uid = Some(st.uid);
        s.saved = saved.cloned();
    }
    if s.revision != st.revision {
        s.revision = st.revision;
        s.preview = None;
        s.mapped.clear();
    }
    let lang = app.ui_language();
    let tr = |v: &'static str| crate::i18n::tr(lang, v);
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr("Create Font")).open(&mut open).default_width(430.).show(ctx, |ui| {
        ui.label(tr("Use closed paths on one artboard per glyph. The width sets the advance."));
        ui.label(tr("Name each artboard A, B, U+0043, etc. or enter the characters in order."));
        let mut changed = false;
        for (label, field) in
            [("Family", &mut s.family), ("Characters", &mut s.sequence), ("Kerning (AV -60, To -30)", &mut s.pairs), ("Sample", &mut s.sample)]
        {
            ui.horizontal(|ui| {
                let label = ui.label(tr(label));
                changed |= ui.text_edit_singleline(field).labelled_by(label.id).changed();
            });
        }
        changed |= ui.add(egui::Slider::new(s.baseline.get_or_insert(800), 0..=1000).text(tr("Baseline from top (1,000 units)"))).changed();
        if changed {
            s.preview = None;
            s.error.clear();
            s.mapped.clear();
        }
        ui.horizontal(|ui| {
            if ui.button(tr("Save Settings")).clicked() {
                action = Some("settings");
            }
            if ui.button(tr("Preview")).clicked() {
                action = Some("");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Export"));
            for ext in ["ttf", "otf", "woff", "woff2", "svg", "ufoz"] {
                if ui.button(ext.to_ascii_uppercase()).clicked() {
                    action = Some(ext);
                }
            }
        });
        if !s.mapped.is_empty() {
            ui.label(&s.mapped);
        }
        if let Some(image) = &s.preview {
            ui.label(tr("The preview shows up to 80 characters and clips text at the right edge."));
            let texture = ctx.load_texture_cached("font-proof", egui::Id::unique("font-proof"), image.clone(), egui::TextureOptions::LINEAR);
            let sample = if s.sample.is_empty() { &s.mapped } else { &s.sample };
            let alt = format!("{} {}", tr("Font preview"), sample.chars().take(80).collect::<String>());
            ui.add(egui::Image::new((texture.id(), egui::vec2(420., 90.))).alt_text(alt));
        }
        if !s.error.is_empty() {
            let (key, detail) = s.error.split_once('\n').unwrap_or((&s.error, ""));
            let message = format!("{} {detail}", crate::i18n::tr(lang, key));
            Notice::new(Tone::Bad, message).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
        }
    });
    if let Some(ext) = action {
        s.error.clear();
        let result = if ext == "settings" { s.store(&mut app.session) } else { s.build(app, ext) };
        if let Err(e) = result {
            s.error = e;
            s.preview = None;
        }
    }
    s.open = open;
    app.ui.font_studio = Some(s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, Shape, shapes};
    use vectorcraft_doc::{Appearance, Document, Node};
    #[test]
    fn settings_survive_native_save_and_skip_unchanged_edits() -> Result<(), String> {
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(Document::new(300., 500.), None);
        let settings = Studio { family: "Proof".into(), sequence: "A".into(), pairs: "AA -20".into(), baseline: Some(800), ..Default::default() };
        settings.store(&mut session)?;
        let rev = session.active().ok_or("Missing document")?.revision;
        settings.store(&mut session)?;
        let state = session.active().ok_or("Missing document")?;
        assert_eq!(state.revision, rev);
        let loaded = vectorcraft_format::load(&vectorcraft_format::save_file(&state.doc)).map_err(|e| e.to_string())?;
        assert_eq!(loaded.unknown.get(KEY), Some(&serde_json::to_value(settings).map_err(|e| e.to_string())?));
        Ok(())
    }
    #[test]
    fn artboard_metrics_and_proof() -> Result<(), String> {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "U+0041".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 50., 260., 420.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let letters = collect(&doc, "", 800)?;
        let (p, width) = letters.get(&'A').ok_or("Missing glyph")?;
        assert_eq!(*width, 600);
        assert_eq!(p.bounding_box(), Rect::new(40., -40., 520., 700.));
        let bytes = export(&letters, "Demo", "", "ttf")?;
        assert!(proof(&bytes, "A")?.pixels.contains(&egui::Color32::BLACK));
        assert!(collect(&doc, "AB", 800).is_err());
        doc.artboards.push(doc.artboards[0].clone());
        assert!(collect(&doc, "", 800).is_err());
        Ok(())
    }
}
