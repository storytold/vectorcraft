use crate::{
    VectorcraftApp,
    file_asks::{self, Owner},
};
use craft::host::PickRequest;
use craft::theme::variant::Tone;
use craft::ui::contract::{Bind, Entry, Politeness, Show as _};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use vectorcraft_engine::font_export::{Features, KEY, Letters, Style, collect_spaced, export};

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
    features: Features,
    sequence: String,
    pairs: String,
    sample: String,
    baseline: Option<u16>,
    #[serde(rename = "autoSpace")]
    auto_space: bool,
    #[serde(default = "default_margin")]
    margin: u16,
    #[serde(skip)]
    gap: Option<u16>,
    #[serde(skip)]
    suggestion: Option<(bool, String, bool)>,
    #[serde(skip)]
    error: String,
    #[serde(skip)]
    preview: Option<std::sync::Arc<egui::ColorImage>>,
    #[serde(skip)]
    mapped: String,
    #[serde(skip)]
    instance_weight: Option<u16>,
    #[serde(skip)]
    instance_name: String,
}

fn default_margin() -> u16 {
    50
}

fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<egui::ColorImage, String> {
    let image = vectorcraft_engine::font_export::proof(bytes, sample, letters, features)?;
    Ok(egui::ColorImage::from_rgba_premultiplied([image.width() as usize, image.height() as usize], image.data()))
}

impl Studio {
    fn store(&mut self, session: &mut vectorcraft_engine::Session) -> Result<(), String> {
        let mut value = serde_json::to_value(&*self).map_err(|e| e.to_string())?;
        value["baseline"] = self.baseline.unwrap_or(800).into();
        session.execute("document.setFontSettings", &value).map(|_| ()).map_err(|e| match e {
            vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
            other => other.to_string(),
        })?;
        self.saved = session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned();
        Ok(())
    }

    fn build(&mut self, app: &mut VectorcraftApp, ext: &str) -> Result<(), String> {
        if app.session.tool_editing() {
            return Err("Finish the current tool edit before working with the font.".into());
        }
        if ext == "kern" {
            let params = serde_json::json!({
                "sample": self.sample, "pairs": self.pairs, "sequence": self.sequence, "baseline": self.baseline.unwrap_or(800),
                "autoSpace": self.auto_space, "margin": self.margin, "gap": self.gap.unwrap_or(50)
            });
            let result = app.session.execute("document.suggestKerning", &params).map_err(|e| match e {
                vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
                other => other.to_string(),
            })?;
            let pairs = result["pairs"].as_str().ok_or("Missing kerning pairs.")?;
            let missing = result["unmapped"].as_str().unwrap_or_default().to_owned();
            self.suggestion = Some((pairs != self.pairs, missing, result["atCapacity"] == true));
            if pairs != self.pairs {
                self.pairs = pairs.to_owned();
                self.preview = None;
            }
            return Ok(());
        }
        let doc = &app.session.active().ok_or("Open a document first.")?.doc;
        let mut letters = collect_spaced(doc, &self.sequence, self.baseline.unwrap_or(800), self.auto_space, self.margin)?;
        self.features.apply(&mut letters)?;
        vectorcraft_engine::font_export::validate(&letters, &self.family, &self.pairs)?;
        self.mapped = letters.keys().take(80).collect();
        if ext.is_empty() {
            let bytes = export(&letters, &self.family, &self.pairs, "ttf")?;
            self.preview = Some(proof(&bytes, if self.sample.is_empty() { &self.mapped } else { &self.sample }, &letters, &self.features)?.into());
            return Ok(());
        }
        letters.check_format(ext)?;
        let style = self.features.style.label().replace(' ', "");
        let request = PickRequest::save("font").file_name(format!("{}-{style}.{ext}", self.family.trim())).filter("Font", &[ext]);
        if app.files_host().files().browser_saves() {
            let bytes = export(&letters, &self.family, &self.pairs, ext)?;
            file_asks::save(app, request, bytes, Owner::Document, |_, _| Ok(serde_json::Value::Null));
        } else {
            let mut params = serde_json::json!({"format":ext,"family":self.family,"sequence":self.sequence,"baseline":self.baseline.unwrap_or(800),"pairs":self.pairs});
            params["autoSpace"] = self.auto_space.into();
            params["margin"] = self.margin.into();
            params["features"] = serde_json::to_value(&self.features).map_err(|e| e.to_string())?;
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
        s = saved.cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_else(|| Studio { margin: 50, ..Default::default() });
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
    egui::Window::new(tr("Create Font")).open(&mut open).default_width(480.).vscroll(true).show(ctx, |ui| {
        ui.label(tr("Use closed paths on one artboard per glyph. The artboard width sets the default advance."));
        ui.label(tr("Name each artboard A, B, U+0043, etc. or enter the characters in order."));
        let mut changed = false;
        ui.collapsing(tr("Font metadata"), |ui| {
            let metadata = &mut s.features.metadata;
            for (caption, value) in [
                ("Version (for example 1.025)", &mut metadata.version),
                ("Designer", &mut metadata.designer),
                ("Designer website", &mut metadata.designer_url),
                ("Manufacturer", &mut metadata.manufacturer),
                ("Manufacturer website", &mut metadata.vendor_url),
                ("Trademark", &mut metadata.trademark),
                ("License website", &mut metadata.license_url),
            ] {
                let label = ui.label(tr(caption));
                changed |= ui.text_edit_singleline(value).labelled_by(label.id).changed();
            }
            for (caption, value) in
                [("Copyright", &mut metadata.copyright), ("Description", &mut metadata.description), ("License text", &mut metadata.license)]
            {
                let label = ui.label(tr(caption));
                changed |= ui.add(egui::TextEdit::multiline(value).desired_rows(2)).labelled_by(label.id).changed();
            }
        });
        for (label, field) in
            [("Family", &mut s.family), ("Characters", &mut s.sequence), ("Kerning (AV -60, To -30)", &mut s.pairs), ("Sample", &mut s.sample)]
        {
            ui.horizontal(|ui| {
                let label = ui.label(tr(label));
                changed |= ui.text_edit_singleline(field).labelled_by(label.id).changed();
            });
        }
        changed |= ui.add(egui::Slider::new(s.baseline.get_or_insert(800), 0..=1000).text(tr("Baseline from top (1,000 units)"))).changed();
        ui.collapsing(tr("Family style"), |ui| {
            let entries = [Style::Regular, Style::Italic, Style::Bold, Style::BoldItalic].map(|style| Entry::new(style, tr(style.label())));
            let style =
                Select::new(tr("Style"), Bind::given(s.features.style), &entries).show(ui).events.committed().copied().unwrap_or(s.features.style);
            if style != s.features.style {
                s.features.style = style;
                if matches!(style, Style::Regular | Style::Bold) {
                    s.features.italic_angle = 0;
                }
                changed = true;
            }
            if matches!(style, Style::Italic | Style::BoldItalic) {
                ui.horizontal(|ui| {
                    let label = ui.label(tr("Italic angle in degrees"));
                    changed |= ui.add(egui::DragValue::new(&mut s.features.italic_angle).range(-45..=45)).labelled_by(label.id).changed();
                });
            }
            if !s.features.weight_masters.is_empty() || !s.features.intermediate_masters.is_empty() {
                ui.label(tr("Named weight instances"));
                let weight = s.instance_weight.get_or_insert(700);
                ui.horizontal(|ui| {
                    let weight_label = ui.label(tr("Weight"));
                    ui.add(egui::DragValue::new(weight).range(401..=900)).labelled_by(weight_label.id);
                    let name_label = ui.label(tr("Style name"));
                    ui.text_edit_singleline(&mut s.instance_name).labelled_by(name_label.id);
                    if ui.add_enabled(!s.instance_name.trim().is_empty(), egui::Button::new(tr("Set instance"))).clicked() {
                        s.features.weight_instances.insert(*weight, s.instance_name.trim().to_owned());
                        changed = true;
                    }
                });
                if (401..900).contains(weight) {
                    let mut rules = s.features.intermediate_masters.get(weight).cloned().unwrap_or_default();
                    let label = ui.label(tr("Intermediate master rules at this weight (A=B)"));
                    let editor = ui.push_id((s.uid, *weight), |ui| ui.text_edit_singleline(&mut rules).labelled_by(label.id));
                    if editor.inner.changed() {
                        if rules.trim().is_empty() {
                            s.features.intermediate_masters.remove(weight);
                        } else {
                            s.features.intermediate_masters.insert(*weight, rules);
                        }
                        changed = true;
                    }
                }
            }
            let mut remove = None;
            for (weight, name) in &s.features.weight_instances {
                ui.horizontal(|ui| {
                    ui.label(format!("{weight} {name}"));
                    if ui.button(format!("{} {weight} {name}", tr("Remove instance"))).clicked() {
                        remove = Some(*weight);
                    }
                });
            }
            if let Some(weight) = remove {
                s.features.weight_instances.remove(&weight);
                changed = true;
            }
            let mut remove_master = None;
            for (weight, rules) in &s.features.intermediate_masters {
                ui.horizontal(|ui| {
                    ui.label(format!("{weight} {rules}"));
                    if ui.button(format!("{} {weight}", tr("Remove master"))).clicked() {
                        remove_master = Some(*weight);
                    }
                });
            }
            if let Some(weight) = remove_master {
                s.features.intermediate_masters.remove(&weight);
                changed = true;
            }
            changed |= ui.checkbox(&mut s.features.width_axis, tr("Width axis")).changed();
            if s.features.width_axis {
                changed |= ui.add(egui::Slider::new(&mut s.features.preview_width, 75..=100).text(tr("Preview width (%)"))).changed();
            }
            let upright = matches!(s.features.style, Style::Regular | Style::Bold);
            changed |= ui.add_enabled(upright || s.features.slant_axis, egui::Checkbox::new(&mut s.features.slant_axis, tr("Slant axis"))).changed();
            if !upright {
                ui.label(tr("The slant axis requires upright base outlines."));
            }
            if s.features.slant_axis {
                changed |= ui.add(egui::Slider::new(&mut s.features.preview_slant, -12..=0).text(tr("Preview slant (degrees)"))).changed();
            }
        });
        changed |= ui.checkbox(&mut s.auto_space, tr("Fit margins to visible outlines")).changed();
        if s.auto_space {
            changed |= ui.add(egui::Slider::new(&mut s.margin, 0..=500).text(tr("Margin on each side"))).changed();
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Slider::new(s.gap.get_or_insert(50), 0..=500).text(tr("Target gap")));
            if ui.button(tr("Suggest Kerning")).clicked() {
                action = Some("kern");
            }
        });
        ui.label(tr("Suggestions use the first 80 characters before substitutions and keep existing pairs."));
        ui.collapsing(tr("OpenType features"), |ui| {
            ui.label(tr("Map each source and replacement to an artboard. Separate rules with commas."));
            let f = &mut s.features;
            for (title, field) in [
                ("Ligatures (fi=ﬁ)", &mut f.ligatures),
                ("Alternates (A=BC)", &mut f.alternates),
                ("Color layers (A=B#FF0000+C#0066FF)", &mut f.layers),
                ("Weight masters (A=B)", &mut f.weight_masters),
            ] {
                let label = ui.label(tr(title));
                changed |= ui.text_edit_singleline(field).labelled_by(label.id).changed();
            }
            if !f.alternates.is_empty() {
                changed |= ui.add(egui::Slider::new(&mut f.preview_alternate, 0..=32).text(tr("Preview alternate (0 for original)"))).changed();
            }
            if !f.weight_masters.is_empty() {
                ui.label(tr("Match the regular and heavy outlines point for point. Export variable fonts as TTF, WOFF or WOFF2."));
                changed |= ui.add(egui::Slider::new(&mut f.preview_weight, 400..=900).text(tr("Preview weight"))).changed();
            }
        });
        if changed {
            s.suggestion = None;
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
        if let Some((added, missing, full)) = &s.suggestion {
            let status = if *full {
                tr("The list contains the maximum of 10,920 kerning pairs.")
            } else if *added {
                tr("The editor added kerning pairs.")
            } else {
                tr("The editor found no new kerning pairs.")
            };
            let message =
                if missing.is_empty() { status.to_string() } else { format!("{status} {} {missing}", tr("The editor skipped unmapped characters.")) };
            Notice::new(Tone::Good, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
        if !s.error.is_empty() {
            let (key, detail) = s.error.split_once('\n').unwrap_or((&s.error, ""));
            let message = format!("{} {detail}", crate::i18n::tr(lang, key));
            Notice::new(Tone::Bad, message).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
        }
    });
    if let Some(ext) = action {
        s.error.clear();
        s.suggestion = None;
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
    use vectorcraft_engine::font_export::collect;
    #[test]
    fn settings_survive_native_save_and_skip_unchanged_edits() -> Result<(), String> {
        let older: Studio = serde_json::from_value(serde_json::json!({"family":"Proof"})).map_err(|e| e.to_string())?;
        assert_eq!(older.margin, 50);
        let mut doc = Document::new(300., 500.);
        doc.unknown.insert(KEY.into(), serde_json::json!({"family":"Proof","sequence":"A","baseline":800,"pairs":"","sample":""}));
        let mut old_session = vectorcraft_engine::Session::new();
        old_session.add_document(doc, None);
        let rev = old_session.active().ok_or("Missing document")?.revision;
        Studio { sequence: "A".into(), ..older }.store(&mut old_session)?;
        assert_eq!(old_session.active().ok_or("Missing document")?.revision, rev);
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(Document::new(300., 500.), None);
        let mut settings = Studio { family: "Proof".into(), sequence: "A".into(), pairs: "AA -20".into(), baseline: Some(800), ..Default::default() };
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
        assert!(proof(&bytes, "A", &letters, &Features::default())?.pixels.contains(&egui::Color32::BLACK));
        assert!(collect(&doc, "AB", 800).is_err());
        doc.artboards.push(doc.artboards[0].clone());
        assert!(collect(&doc, "", 800).is_err());
        Ok(())
    }
}
