use crate::{
    VectorcraftApp,
    file_asks::{self, Owner},
};
use craft::host::PickRequest;
use craft::theme::variant::Tone;
use craft::ui::contract::{Bind, Entry, Politeness, Show as _};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use vectorcraft_engine::font_export::{Features, GlyphMetrics, KEY, Letters, Style, collect_for_metric_defaults, collect_with_metrics, export};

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
    import_characters: String,
    #[serde(skip)]
    metric_character: String,
    #[serde(skip)]
    palette_notice: Option<(bool, String)>,
    #[serde(skip)]
    palette_focus: Option<(char, usize, bool)>,
    #[serde(skip)]
    instance_weight: Option<u16>,
    #[serde(skip)]
    instance_name: String,
    #[serde(skip)]
    editing_set: Option<u8>,
}

fn default_margin() -> u16 {
    50
}

fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<egui::ColorImage, String> {
    let image = vectorcraft_engine::font_export::proof(bytes, sample, letters, features)?;
    Ok(egui::ColorImage::from_rgba_premultiplied([image.width() as usize, image.height() as usize], image.data()))
}

fn edit_palettes(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang) -> bool {
    let features = &mut studio.features;
    let notice = &mut studio.palette_notice;
    let focus = &mut studio.palette_focus;
    let tr = |s| crate::i18n::tr(lang, s);
    let colors = features.layer_colors();
    let mut changed = false;
    if colors.is_empty() && features.palettes.is_empty() {
        return false;
    }
    ui.collapsing(tr("Color palettes"), |ui| {
        let mut reorder = None;
        egui::ScrollArea::vertical().id_salt("font-layers-order").max_height(160.).show(ui, |ui| {
            for (ch, layers) in features.color_layer_rows() {
                ui.label(format!("{} {ch}", tr("Layers for")));
                for (index, layer) in layers.iter().enumerate() {
                    let occurrence = layers[..index].iter().filter(|previous| *previous == layer).count();
                    ui.push_id((ch, layer, occurrence), |ui| {
                        ui.horizontal(|ui| {
                            ui.label(*layer);
                            let number = index + 1;
                            let glyph = ch.to_string();
                            let number = number.to_string();
                            let up = tr("Move {glyph} layer {number} up").replace("{number}", &number).replace("{glyph}", &glyph);
                            let down = tr("Move {glyph} layer {number} down").replace("{number}", &number).replace("{glyph}", &glyph);
                            let up = ui.button(up);
                            if up.gained_focus() {
                                up.scroll_to_me(None);
                            }
                            if *focus == Some((ch, index, true)) {
                                up.request_focus();
                                up.scroll_to_me(None);
                                *focus = None;
                            }
                            if up.clicked() {
                                if let Some(to) = index.checked_sub(1) {
                                    reorder = Some((ch, index, to));
                                } else {
                                    *notice = Some((true, format!("This is the first layer for\n{ch}")));
                                }
                            }
                            let down = ui.button(down);
                            if down.gained_focus() {
                                down.scroll_to_me(None);
                            }
                            if *focus == Some((ch, index, false)) {
                                down.request_focus();
                                down.scroll_to_me(None);
                                *focus = None;
                            }
                            if down.clicked() {
                                if index + 1 < layers.len() {
                                    reorder = Some((ch, index, index + 1));
                                } else {
                                    *notice = Some((true, format!("This is the last layer for\n{ch}")));
                                }
                            }
                        })
                    });
                }
            }
        });
        if let Some((ch, from, to)) = reorder {
            match features.move_color_layer(ch, from, to) {
                Ok(true) => {
                    changed = true;
                    *focus = Some((ch, to, to < from));
                    *notice = Some((true, format!("Layer moved to position\n{ch} {}", to + 1)));
                    ui.ctx().request_repaint();
                }
                Ok(false) => {}
                Err(error) => *notice = Some((false, error)),
            }
        }
        if let Some((success, message)) = notice {
            let tone = if *success { Tone::Good } else { Tone::Bad };
            let (key, detail) = message.split_once('\n').unwrap_or((message.as_str(), ""));
            let message = format!("{} {detail}", crate::i18n::tr(lang, key));
            Notice::new(tone, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
        let count = features.palettes.len();
        let mut entries = vec![Entry::new(0, tr("Original colors"))];
        entries.extend((1..=count).map(|index| Entry::new(index, format!("{} {index}", tr("Palette")))));
        let selected = Select::new(tr("Preview palette"), Bind::given(features.preview_palette), &entries)
            .show(ui)
            .events
            .committed()
            .copied()
            .unwrap_or(features.preview_palette);
        if selected != features.preview_palette {
            features.preview_palette = selected;
            changed = true;
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(count < 15 && !colors.is_empty(), egui::Button::new(tr("Add palette"))).clicked() {
                features.palettes.push(Default::default());
                features.preview_palette = count + 1;
                changed = true;
            }
            if ui.add_enabled(selected > 0 && selected <= count, egui::Button::new(tr("Remove palette"))).clicked() {
                features.palettes.remove(selected - 1);
                features.preview_palette = 0;
                changed = true;
            }
        });
        if let Some(palette) = features.preview_palette.checked_sub(1).and_then(|i| features.palettes.get_mut(i)) {
            egui::ScrollArea::vertical().id_salt("font-palette-colors").max_height(150.).show(ui, |ui| {
                let stale: Vec<_> = palette.keys().filter(|code| !colors.iter().any(|(key, _)| key.eq_ignore_ascii_case(code))).cloned().collect();
                for key in stale {
                    let remove = ui.button(format!("{} #{key}", tr("Remove unused replacement")));
                    if remove.gained_focus() {
                        remove.scroll_to_me(None);
                    }
                    if remove.clicked() {
                        palette.remove(&key);
                        changed = true;
                    }
                }
                for (key, original) in colors {
                    ui.horizontal(|ui| {
                        ui.label(format!("#{key}"));
                        let mut color = palette.iter().find_map(|(code, rgb)| code.eq_ignore_ascii_case(&key).then_some(*rgb)).unwrap_or(original);
                        let mut updated = false;
                        for (component, name) in color.iter_mut().zip(["Red", "Green", "Blue"]) {
                            let label = ui.label(format!("{} #{key}", tr(name)));
                            let field = ui.add(egui::DragValue::new(component).range(0..=255)).labelled_by(label.id);
                            if field.gained_focus() {
                                field.scroll_to_me(None);
                            }
                            updated |= field.changed();
                        }
                        if updated {
                            palette.retain(|code, _| !code.eq_ignore_ascii_case(&key));
                            if color != original {
                                palette.insert(key, color);
                            }
                            changed = true;
                        }
                        let [r, g, b] = color;
                        ui.label(format!("#{r:02X}{g:02X}{b:02X}"));
                    });
                }
            });
        }
    });
    changed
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

    fn set_custom_metrics(&mut self, doc: &vectorcraft_doc::Document) -> Result<(), String> {
        let mut chars = self.metric_character.chars();
        let ch = chars.next().filter(|_| chars.next().is_none()).ok_or("Enter one mapped character.")?;
        if self.features.glyph_metrics.contains_key(&ch) {
            return Err("Metrics already set for this character. Edit or reset them below.".into());
        }
        let glyphs = collect_for_metric_defaults(doc, &self.sequence, self.baseline.unwrap_or(800), self.auto_space, self.margin, &self.features)?;
        let (outline, advance) = glyphs.get(&ch).ok_or("Enter one mapped character.")?;
        if outline.is_empty() {
            return Err("Draw the glyph before setting custom metrics.".into());
        }
        let left_bearing = self.features.default_bearing(&glyphs, ch)?;
        if !(-16000..=16000).contains(&left_bearing) {
            return Err("Use a left bearing between -16,000 and 16,000 font units.".into());
        }
        self.features.glyph_metrics.insert(ch, GlyphMetrics { advance: *advance, left_bearing });
        Ok(())
    }

    fn build(&mut self, app: &mut VectorcraftApp, ext: &str) -> Result<(), String> {
        if app.session.tool_editing() {
            return Err("Finish the current tool edit before working with the font.".into());
        }
        if ext == "import" {
            let characters = self.import_characters.clone();
            if characters.is_empty() || characters.chars().take(257).count() > 256 {
                return Err("Enter 1 to 256 characters to import.".into());
            }
            let request = PickRequest::open("font outlines").filter("Font", &["ttf", "otf"]);
            file_asks::ask(app, request, Owner::Document, move |app, picked| {
                if let craft::host::Picked::Failed(error) = picked {
                    return Err(error);
                }
                if let craft::host::Picked::Contents(files) = &picked
                    && files.first().is_some_and(|(_, bytes)| bytes.len() > vectorcraft_engine::font_export::MAX_FONT_IMPORT_BYTES)
                {
                    return Err("Choose a font file of at most 32 MiB.".into());
                }
                let Some(mut params) = file_asks::open_params(&picked) else { return Ok(serde_json::Value::Null) };
                params.insert("characters".into(), characters.into());
                let result = app.run("document.importFontOutlines", params.into())?;
                if let Some(warning) = result["warning"].as_str() {
                    let warning = crate::i18n::tr(app.ui_language(), warning).to_owned();
                    app.status(warning);
                }
                Ok(result)
            });
            return Ok(());
        }
        if ext == "kern" {
            let params = serde_json::json!({
                "sample": self.sample, "pairs": self.pairs, "sequence": self.sequence, "baseline": self.baseline.unwrap_or(800),
                "autoSpace": self.auto_space, "margin": self.margin, "gap": self.gap.unwrap_or(50), "features": self.features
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
        let mut letters = collect_with_metrics(doc, &self.sequence, self.baseline.unwrap_or(800), self.auto_space, self.margin, &self.features, ext)?;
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
    let uid = s.uid;
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr("Create Font")).open(&mut open).default_width(480.).vscroll(true).show(ctx, |ui| {
        ui.push_id(uid, |ui| {
            ui.label(tr("Use closed paths on one artboard per glyph. The artboard width sets the default advance."));
            ui.label(tr("Name each artboard A, B, U+0043, etc. or enter the characters in order."));
            ui.collapsing(tr("Import font outlines"), |ui| {
                let label = ui.label(tr("Characters to import"));
                ui.text_edit_singleline(&mut s.import_characters).labelled_by(label.id);
                if ui.button(tr("Choose TTF or OTF")).clicked() {
                    action = Some("import");
                }
            });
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
            ui.collapsing(tr("Family style"), |ui| {
                let entries = [Style::Regular, Style::Italic, Style::Bold, Style::BoldItalic].map(|style| Entry::new(style, tr(style.label())));
                let style = Select::new(tr("Style"), Bind::given(s.features.style), &entries)
                    .show(ui)
                    .events
                    .committed()
                    .copied()
                    .unwrap_or(s.features.style);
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
                        ui.push_id((s.uid, "instance-name"), |ui| {
                            ui.text_edit_singleline(&mut s.instance_name).labelled_by(name_label.id);
                        });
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
                changed |=
                    ui.add_enabled(upright || s.features.slant_axis, egui::Checkbox::new(&mut s.features.slant_axis, tr("Slant axis"))).changed();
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
                if !s.features.glyph_metrics.is_empty() {
                    ui.label(tr("Custom glyph metrics override margin fitting. Reset a glyph's metrics to use the fitted margins."));
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Slider::new(s.gap.get_or_insert(50), 0..=500).text(tr("Target gap")));
                if ui.button(tr("Suggest Kerning")).clicked() {
                    action = Some("kern");
                }
            });
            ui.label(tr("Suggestions use the first 80 characters before substitutions and keep existing pairs."));
            ui.collapsing(tr("Glyph metrics"), |ui| {
                let label = ui.label(tr("Character for custom metrics"));
                ui.text_edit_singleline(&mut s.metric_character).labelled_by(label.id);
                if ui.button(tr("Set custom metrics")).clicked() {
                    match s.set_custom_metrics(&st.doc) {
                        Ok(()) => changed = true,
                        Err(error) => s.error = error,
                    }
                }
                let mut remove = None;
                egui::ScrollArea::vertical().id_salt("imported-glyph-metrics").max_height(170.).show(ui, |ui| {
                    for (ch, metrics) in &mut s.features.glyph_metrics {
                        ui.horizontal(|ui| {
                            ui.label(ch.to_string());
                            let advance = ui.label(format!("{} {ch}", tr("Advance")));
                            changed |= ui.add(egui::DragValue::new(&mut metrics.advance).range(0..=16000)).labelled_by(advance.id).changed();
                            let bearing = ui.label(format!("{} {ch}", tr("Left bearing")));
                            changed |=
                                ui.add(egui::DragValue::new(&mut metrics.left_bearing).range(-16000..=16000)).labelled_by(bearing.id).changed();
                            if ui.button(format!("{} {ch}", tr("Reset metrics"))).clicked() {
                                remove = Some(*ch);
                            }
                        });
                    }
                });
                if let Some(ch) = remove {
                    s.features.glyph_metrics.remove(&ch);
                    changed = true;
                }
            });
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
                ui.collapsing(tr("Small caps, fractions and contextual alternates"), |ui| {
                    for (caption, rules) in [
                        ("Small caps (a=ᴀ)", &mut f.small_caps),
                        ("Fractions (1/2=½)", &mut f.fractions),
                        ("Contextual alternates (ABA=C)", &mut f.contextual),
                    ] {
                        let label = ui.label(tr(caption));
                        changed |= ui.text_edit_singleline(rules).labelled_by(label.id).changed();
                    }
                    let number = s.editing_set.get_or_insert(1);
                    let label = ui.label(tr("Stylistic set"));
                    ui.add(egui::DragValue::new(number).range(1..=20)).labelled_by(label.id);
                    let mut rules = f.stylistic_sets.get(number).cloned().unwrap_or_default();
                    let label = ui.label(tr("Replacements (A=B)"));
                    let editor = ui.push_id((s.uid, *number), |ui| ui.text_edit_singleline(&mut rules).labelled_by(label.id));
                    if editor.inner.changed() {
                        if rules.trim().is_empty() {
                            f.stylistic_sets.remove(number);
                        } else {
                            f.stylistic_sets.insert(*number, rules);
                        }
                        changed = true;
                    }
                    let mut tags =
                        vec![("smcp".to_owned(), tr("Preview small caps").to_owned()), ("frac".to_owned(), tr("Preview fractions").to_owned())];
                    tags.push((format!("ss{number:02}"), tr("Preview this stylistic set").to_owned()));
                    for (tag, label) in tags {
                        let mut active = f.preview_features.contains(&tag);
                        if ui.checkbox(&mut active, label).changed() {
                            if active {
                                f.preview_features.push(tag);
                            } else {
                                f.preview_features.retain(|value| value != &tag);
                            }
                            changed = true;
                        }
                    }
                });
                changed |= edit_palettes(ui, &mut s, lang);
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
                let message = if missing.is_empty() {
                    status.to_string()
                } else {
                    format!("{status} {} {missing}", tr("The editor skipped unmapped characters."))
                };
                Notice::new(Tone::Good, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            if !s.error.is_empty() {
                let (key, detail) = s.error.split_once('\n').unwrap_or((&s.error, ""));
                let message = format!("{} {detail}", crate::i18n::tr(lang, key));
                Notice::new(Tone::Bad, message).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
        });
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

    #[test]
    fn setting_custom_metrics_reports_duplicates_and_preserves_edits() -> Result<(), String> {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 50., 260., 420.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut studio = Studio { metric_character: "B".into(), ..Default::default() };
        assert_eq!(studio.set_custom_metrics(&doc).err().as_deref(), Some("Enter one mapped character."));
        assert!(studio.features.glyph_metrics.is_empty());
        studio.metric_character = "A".into();
        studio.set_custom_metrics(&doc)?;
        let metric = studio.features.glyph_metrics.get_mut(&'A').ok_or("Missing metrics")?;
        metric.advance += 20;
        let edited_advance = metric.advance;
        assert_eq!(studio.set_custom_metrics(&doc).err().as_deref(), Some("Metrics already set for this character. Edit or reset them below."));
        assert_eq!(studio.features.glyph_metrics[&'A'].advance, edited_advance);
        Ok(())
    }
    /// Switching documents clears keyboard focus from Create Font controls.
    #[test]
    fn a_control_focused_in_one_document_is_not_focused_in_another() {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for name in ["One", "Two"] {
            app.run("file.new", serde_json::json!({"width": 300, "height": 500, "name": name})).unwrap();
        }
        app.session.set_active(0);
        let uid = app.session.active().map(|st| st.uid);
        let features = Features { ligatures: "f=g".into(), small_caps: "a=b".into(), ..Default::default() };
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), features, ..Default::default() });
        let mut panel = Panel::showing(app, |app, ui| show(app, ui.ctx()));
        panel.room(egui::vec2(800., 1600.));
        let edge = panel.rect("Resize window bottom edge");
        panel.drag_to("Resize window bottom edge", egui::pos2(edge.center().x, 1500.), egui::Modifiers::NONE);
        panel.focus("Fit margins to visible outlines");
        assert!(panel.ctx().memory(|m| m.focused()).is_some(), "the fit margins checkbox takes the focus");
        panel.app().session.set_active(1);
        panel.frame();
        panel.frame();
        assert_eq!(panel.ctx().memory(|m| m.focused()), None, "the focus of the fit margins checkbox carries over to the other document");
        // Open the sections in both documents, so each nested field is on screen in the other document too.
        let sections = [("OpenType features", "Ligatures (fi=ﬁ)"), ("Small caps, fractions and contextual alternates", "Small caps (a=ᴀ)")];
        let shown = |panel: &Panel, label: &str| panel.texts().iter().any(|(text, _)| text == label);
        for doc in [1, 0] {
            panel.app().session.set_active(doc);
            panel.frame();
            for (section, field) in sections {
                if !shown(&panel, field) {
                    panel.click(section);
                    panel.advance(1.);
                    panel.frame();
                }
                assert!(shown(&panel, field), "document {doc} shows the {field} field");
            }
        }
        for value in ["Proof", "f=g", "a=b"] {
            let field = panel.rect_role_with_value(craft::ui::contract::Role::TEXT_INPUT, value);
            panel.click_at(field.center());
            assert!(panel.ctx().memory(|m| m.focused()).is_some(), "the field showing {value} takes the focus");
            panel.app().session.set_active(1);
            panel.frame();
            panel.frame();
            for (_, field) in sections {
                assert!(shown(&panel, field), "the other document shows the {field} field");
            }
            assert_eq!(panel.ctx().memory(|m| m.focused()), None, "the focus of the field showing {value} carries over to the other document");
            panel.app().session.set_active(0);
            panel.frame();
        }
    }
}
