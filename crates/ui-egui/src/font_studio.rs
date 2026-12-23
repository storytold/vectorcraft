use crate::{
    VectorcraftApp,
    file_asks::{self, Owner},
};
use craft::behavior::{ColumnKey, ColumnWidth, keyed};
use craft::host::{PickKind, PickRequest, Picked};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{
    Bind, ColumnSpec, Entry, Politeness, Props as _, Scroll, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, announce,
};
use craft::ui::dialog::Dialog;
use craft::ui::layout_components::Stack;
use craft::ui::list::ListRow;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::runtime::focus::{self, FocusTarget, Initial};
use craft::ui::table::Table;
use craft::ui::text::TextField;
use vectorcraft_engine::font_collection::{STYLES, collection_documents, export_collection, face_detail};
use vectorcraft_engine::font_export::GlyphFilter;
use vectorcraft_engine::font_export::{
    ARTBOARD_NAME_MAPPING_GUIDANCE, CHARACTER_SETS, Features, GlyphMetrics, KEY, Letters, MAX_ADDED_GLYPH_ARTBOARDS, MAX_CUSTOM_CHARACTER_SETS,
    MAX_FONT_FEATURE_FILE_BYTES, MAX_KERNING_PAIRS, MAX_MAPPED_GLYPHS, Metric, MetricLink, Style, builtin_character_set, character_set_coverage,
    collect_for_metric_defaults, collect_with_metrics, export, export_for_session, glyph_artboards, glyph_coverage, kerning_pairs,
    require_saved_artboard_name_mapping, spacing_csv, validate_character_set, validate_png_sample, validate_web_sample, web_package_for_session,
};
use vectorcraft_engine::font_specimen::{COMMAND as SPECIMEN_COMMAND, DEFAULT_SIZES, check_sample_limits, specimen};

mod master_view;

/// The focused control the Create Font body is scrolling into view, and the body's last scroll to it.
#[derive(Clone, Debug)]
struct FocusReveal {
    id: egui::Id,
    last_attempt: Option<RevealAttempt>,
}

/// One scroll of the Create Font body to a focused control: the control's rect, the part of it no clip cut off, and the
/// time the scroll's animation ends.
#[derive(Clone, Debug)]
struct RevealAttempt {
    rect: egui::Rect,
    visible: egui::Rect,
    settles_at: f64,
}

#[derive(Clone, Debug)]
struct PaletteColors {
    revision: u64,
    sequence: String,
    baseline: u16,
    layers: String,
    working: vectorcraft_color::cms::ColorSettings,
    profiles_generation: u64,
    colors: Vec<(String, [u8; 3])>,
    error: Option<String>,
}

/// The picked path or browser contents, and the exact collection the face list describes.
#[derive(Clone)]
pub(crate) struct PendingCollection {
    params: std::sync::Arc<serde_json::Map<String, serde_json::Value>>,
    faces: Vec<CollectionFace>,
    selected: Option<u32>,
    scope: vectorcraft_engine::file_access::ScopeHandle,
    automated: bool,
}

impl std::fmt::Debug for PendingCollection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingCollection").field("faces", &self.faces.len()).field("selected", &self.selected).finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
struct CollectionFace {
    index: u32,
    family: Option<String>,
    style: Option<String>,
    format: Option<String>,
}

#[derive(Clone, Debug)]
enum CoverageImport {
    Inline,
    NativeCollection(PendingCollection),
    NativeStandalone,
}

/// The captured font and the current character selection in the coverage browser.
#[derive(Clone, Debug)]
pub(crate) struct PendingFontCoverage {
    font: vectorcraft_engine::FontOutlineBrowse,
    import: CoverageImport,
    face: Option<u32>,
    coverage: Option<vectorcraft_engine::FontOutlineCoverage>,
    chosen: Vec<char>,
    find: String,
    filtered: Option<Vec<char>>,
    page: usize,
    error: Option<String>,
}

impl PendingFontCoverage {
    fn new(font: vectorcraft_engine::FontOutlineBrowse, import: CoverageImport) -> Result<Self, String> {
        let (face, coverage) =
            if font.faces().is_some() { (None, None) } else { (Some(0), Some(font.coverage(0).map_err(|error| error.to_string())?)) };
        Ok(Self { font, import, face, coverage, chosen: vec![], find: String::new(), filtered: None, page: 0, error: None })
    }

    fn select_face(&mut self, face: Option<u32>) {
        self.face = face;
        self.chosen.clear();
        self.find.clear();
        self.filtered = None;
        self.page = 0;
        self.error = None;
        self.coverage = face.and_then(|index| match self.font.coverage(index) {
            Ok(coverage) => Some(coverage),
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        });
    }

    fn find_characters(&mut self) {
        self.page = 0;
        let Some(coverage) = &self.coverage else { return };
        let find = self.find.trim();
        self.filtered = if find.is_empty() {
            None
        } else {
            let mut wanted: Vec<char> = if let Some(code) = find.strip_prefix("U+").or_else(|| find.strip_prefix("u+")) {
                u32::from_str_radix(code, 16).ok().and_then(char::from_u32).into_iter().collect()
            } else {
                find.chars().collect()
            };
            wanted.sort_unstable();
            wanted.dedup();
            wanted.retain(|ch| coverage.characters.binary_search(ch).is_ok());
            Some(wanted)
        };
    }

    fn characters(&self) -> &[char] {
        self.filtered.as_deref().or_else(|| self.coverage.as_ref().map(|coverage| coverage.characters.as_slice())).unwrap_or_default()
    }
}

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
    opened_glyph: Option<u32>,
    /// The control that took the focus, while the body scrolls it into view.
    #[serde(skip)]
    reveal: Option<FocusReveal>,
    /// The last measured dialog width needed by the body's widest row.
    #[serde(skip)]
    min_dialog_width: f32,
    /// Where the dialog opened and the last measured size that shows the whole body. The dialog keeps that top left
    /// and takes that size until the user resizes it; a dialog the user moved grows from where it was put.
    #[serde(skip)]
    fit_dialog_rect: Option<egui::Rect>,
    #[serde(skip)]
    error: String,
    #[serde(skip)]
    preview: Option<Vec<std::sync::Arc<egui::ColorImage>>>,
    #[serde(skip)]
    spacing: Option<Vec<vectorcraft_engine::font_export::SpacingGlyph>>,
    #[serde(skip)]
    mapped: String,
    #[serde(skip)]
    import_characters: String,
    #[serde(skip)]
    metric_character: String,
    #[serde(skip)]
    metric_link_target: Option<Metric>,
    #[serde(skip)]
    metric_link_source: String,
    #[serde(skip)]
    metric_link_source_kind: Option<Metric>,
    #[serde(skip)]
    metric_link_scale: Option<f64>,
    #[serde(skip)]
    metric_link_offset: i16,
    #[serde(skip)]
    coverage: String,
    #[serde(skip)]
    coverage_filter: String,
    #[serde(skip)]
    glyph_filter: GlyphFilter,
    #[serde(skip)]
    assign_characters: String,
    #[serde(skip)]
    assign_use_names: bool,
    #[serde(skip)]
    assigned_artboards: Option<(u64, usize, String)>,
    /// Whether the next frame announces the assignment result, also when the notice already shows the same text.
    #[serde(skip)]
    assigned_announce: bool,
    #[serde(skip)]
    coverage_page: usize,
    #[serde(skip)]
    missing_page: usize,
    #[serde(skip)]
    pair: Option<(char, char)>,
    #[serde(skip)]
    checked_format: Option<&'static str>,
    /// The last outline check with the document revision it read. It shows until the document or the font settings change.
    #[serde(skip)]
    audit: Option<(u64, vectorcraft_engine::font_export::OutlineAudit)>,
    /// Whether the next frame announces the outline check, also when its report already shows the same text.
    #[serde(skip)]
    audit_announce: bool,
    #[serde(skip)]
    audit_page: usize,
    #[serde(skip)]
    master_view: master_view::State,
    #[serde(skip)]
    specimen_sizes: Option<Vec<f64>>,
    /// The number of the PDF specimen export whose sizes may still show. A later export or a settings change drops it,
    /// so a save that finishes afterwards shows no notice.
    #[serde(skip)]
    specimen_export: Option<u64>,
    #[serde(skip)]
    kern_left: String,
    #[serde(skip)]
    kern_right: String,
    #[serde(skip)]
    kern_delta: i16,
    #[serde(skip)]
    palette_notice: Option<(bool, String)>,
    #[serde(skip)]
    palette_focus: Option<(char, usize, bool)>,
    #[serde(skip)]
    palette_colors: Option<PaletteColors>,
    #[serde(skip)]
    instance_weight: Option<u16>,
    #[serde(skip)]
    instance_name: String,
    #[serde(skip)]
    editing_set: Option<u8>,
    #[serde(skip)]
    variation_base: String,
    #[serde(skip)]
    variation_selector: String,
    #[serde(skip)]
    variation_target: String,
    #[serde(rename = "characterSets", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    character_sets: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    character_set: usize,
    #[serde(skip)]
    character_set_name: String,
    /// The last custom set change, in English, with the characters it applied to. It shows until
    /// another set is picked or the characters change.
    #[serde(skip)]
    character_set_notice: Option<(&'static str, String)>,
    /// Whether the next frame announces the notice: each save, replace and remove is announced, also when the
    /// notice already shows the same text.
    #[serde(skip)]
    character_set_announce: bool,
    #[serde(skip)]
    add_all_missing: bool,
}

fn default_margin() -> u16 {
    50
}

#[cfg(test)]
fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<egui::ColorImage, String> {
    let image = vectorcraft_engine::font_export::proof_sample(bytes, sample, letters, features)?;
    Ok(egui::ColorImage::from_rgba_premultiplied([image.width() as usize, image.height() as usize], image.data()))
}

fn variation_sequences_ui(ui: &mut egui::Ui, studio: &mut Studio, doc: &vectorcraft_doc::Document, lang: crate::i18n::Lang) -> bool {
    let tr = |text| crate::i18n::tr(lang, text);
    let mut changed = false;
    section(ui, tr("Unicode variation sequences"), |ui| {
        ui.label(tr("Name an alternate artboard glyph:A.alt. Leave the target name empty for the original glyph."));
        TextField::new(tr("Variation base character (U+0041)"), Bind::bound(&mut studio.variation_base)).show(ui);
        TextField::new(tr("Variation selector (U+FE00)"), Bind::bound(&mut studio.variation_selector)).show(ui);
        TextField::new(tr("Alternate glyph name"), Bind::bound(&mut studio.variation_target)).show(ui);
        if Button::new(tr("Set variation sequence")).show(ui).clicked() {
            let result = vectorcraft_engine::font_export::parse_variation_sequence(
                &studio.variation_base,
                &studio.variation_selector,
                &studio.variation_target,
            )
            .and_then(|sequence| {
                if let Some(name) = &sequence.glyph
                    && !vectorcraft_engine::font_export::named_glyph_artboards(doc)?.contains_key(name.as_str())
                {
                    return Err(format!("Map the variation sequence to an existing named glyph.\n{name}"));
                }
                Ok(sequence)
            });
            match result {
                Ok(sequence) => {
                    let rules = &mut studio.features.variation_sequences;
                    rules.retain(|rule| (rule.base, rule.selector) != (sequence.base, sequence.selector));
                    rules.push(sequence);
                    rules.sort_by_key(|rule| (rule.base, rule.selector));
                    changed = true;
                }
                Err(error) => studio.error = error,
            }
        }
        let mut remove = None;
        for (index, sequence) in studio.features.variation_sequences.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                let pair = format!("U+{:04X} U+{:04X}", u32::from(sequence.base), u32::from(sequence.selector));
                ui.label(format!("{pair}  {}", sequence.glyph.as_deref().unwrap_or_else(|| tr("Original glyph"))));
                if Button::new(format!("{} {pair}", tr("Remove"))).show(ui).clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            studio.features.variation_sequences.remove(index);
            changed = true;
        }
    });
    changed
}
fn edit_palettes(ui: &mut egui::Ui, studio: &mut Studio, doc: &vectorcraft_doc::Document, lang: crate::i18n::Lang) -> bool {
    let tr = |s| crate::i18n::tr(lang, s);
    let mut changed = false;
    if studio.features.layers.trim().is_empty() && studio.features.palettes.is_empty() {
        return false;
    }
    section(ui, tr("Color palettes"), |ui| {
        studio.refresh_palette_colors(doc);
        let Some(cache) = studio.palette_colors.as_ref() else { return };
        let colors = &cache.colors;
        let features = &mut studio.features;
        let notice = &mut studio.palette_notice;
        let focus = &mut studio.palette_focus;
        if let Some(error) = &cache.error {
            let (key, detail) = error.split_once('\n').unwrap_or((error.as_str(), ""));
            let translated = crate::i18n::tr(lang, key);
            let message = if detail.is_empty() { translated.to_owned() } else { format!("{translated} {detail}") };
            Notice::new(Tone::Bad, message).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
        }
        let mut reorder = None;
        egui::ScrollArea::vertical().id_salt("font-layers-order").max_height(160.).show(ui, |ui| {
            for (ch, layers) in features.color_layer_rows() {
                ui.label(format!("{} {ch}", tr("Layers for")));
                for (index, layer) in layers.iter().enumerate() {
                    let occurrence = layers[..index].iter().filter(|previous| *previous == layer).count();
                    ui.push_id((ch, layer, occurrence), |ui| {
                        ui.horizontal_wrapped(|ui| {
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
        ui.horizontal_wrapped(|ui| {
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
                let (replacements, stale) = palette_rows(palette, colors, cache.error.is_none());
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
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("#{key}"));
                        let mut color = replacements.get(key).copied().unwrap_or(*original);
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
                            palette.retain(|code, _| !code.eq_ignore_ascii_case(key));
                            if color != *original {
                                palette.insert(key.clone(), color);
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

/// Index a displayed palette against its sorted uppercase source colors. Keep the first matching
/// replacement in stored key order, and list unused keys with their original spelling only when
/// all source colors have been collected successfully.
fn palette_rows(
    palette: &std::collections::BTreeMap<String, [u8; 3]>,
    colors: &[(String, [u8; 3])],
    sources_complete: bool,
) -> (std::collections::HashMap<String, [u8; 3]>, Vec<String>) {
    let mut replacements = std::collections::HashMap::with_capacity(palette.len());
    let mut stale = Vec::new();
    for (key, color) in palette {
        let normalized = key.to_ascii_uppercase();
        if sources_complete && colors.binary_search_by(|(source, _)| source.cmp(&normalized)).is_err() {
            stale.push(key.clone());
        } else {
            replacements.entry(normalized).or_insert(*color);
        }
    }
    (replacements, stale)
}

fn metric_label(metric: Metric) -> &'static str {
    match metric {
        Metric::Advance => "Advance",
        Metric::Left => "Left bearing",
        Metric::Right => "Right bearing",
    }
}

fn linked_metrics_ui(ui: &mut egui::Ui, studio: &mut Studio, action: &mut Option<&'static str>, lang: crate::i18n::Lang) -> bool {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let mut changed = false;
    section(ui, tr("Linked glyph metrics"), |ui| {
        ui.label(tr("Linked values update when you set a link or select Update linked metrics."));
        let target_label = tr("Target character");
        ui.label(target_label);
        let target_field = TextField::new(target_label, Bind::bound(&mut studio.metric_character)).limit(None).escape_keeps().show(ui).response.id;
        let target = studio.metric_link_target.unwrap_or(Metric::Advance);
        let source = studio.metric_link_source_kind.unwrap_or(Metric::Advance);
        let entries = [Metric::Advance, Metric::Left, Metric::Right].map(|metric| Entry::new(metric, tr(metric_label(metric))));
        studio.metric_link_target =
            Some(Select::new(tr("Target metric"), Bind::given(target), &entries).show(ui).events.committed().copied().unwrap_or(target));
        let label = tr("Source character");
        ui.label(label);
        TextField::new(label, Bind::bound(&mut studio.metric_link_source)).limit(None).escape_keeps().show(ui);
        studio.metric_link_source_kind =
            Some(Select::new(tr("Source metric"), Bind::given(source), &entries).show(ui).events.committed().copied().unwrap_or(source));
        ui.horizontal_wrapped(|ui| {
            let scale = ui.label(tr("Scale"));
            ui.add(egui::DragValue::new(studio.metric_link_scale.get_or_insert(1.0)).speed(0.05).range(-100.0..=100.0)).labelled_by(scale.id);
            let offset = ui.label(tr("Offset"));
            ui.add(egui::DragValue::new(&mut studio.metric_link_offset).range(-16000..=16000)).labelled_by(offset.id);
        });
        if ui.button(tr("Set metric link")).clicked() {
            *action = Some("metric-link-set");
        }
        if ui.add_enabled(!studio.features.glyph_metric_links.is_empty(), egui::Button::new(tr("Update linked metrics"))).clicked() {
            *action = Some("metric-link-update");
        }
        let mut remove = None;
        for (&ch, links) in &studio.features.glyph_metric_links {
            for (metric, link) in [(Metric::Advance, &links.advance), (Metric::Left, &links.left), (Metric::Right, &links.right)] {
                if let Some(link) = link {
                    ui.push_id((ch, metric as u8), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let link_name = format!("{ch} {} = {} {}", tr(metric_label(metric)), link.glyph, tr(metric_label(link.metric)));
                            ui.label(format!("{link_name} × {} + {}", link.scale, link.offset));
                            let button = ui.button(tr("Remove link"));
                            ui.ctx().accesskit_node_builder(button.id, |node| node.set_label(format!("{} {link_name}", tr("Remove link"))));
                            if button.clicked() {
                                remove = Some((ch, metric, button.has_focus()));
                            }
                        });
                    });
                }
            }
        }
        if let Some((ch, metric, had_focus)) = remove
            && let Some(links) = studio.features.glyph_metric_links.get_mut(&ch)
        {
            match metric {
                Metric::Advance => links.advance = None,
                Metric::Left => links.left = None,
                Metric::Right => links.right = None,
            }
            if links.advance.is_none() && links.left.is_none() && links.right.is_none() {
                studio.features.glyph_metric_links.remove(&ch);
            }
            if had_focus {
                focus::request(ui.ctx(), FocusTarget::Id(target_field));
            }
            changed = true;
        }
    });
    changed
}

impl Studio {
    fn refresh_palette_colors(&mut self, doc: &vectorcraft_doc::Document) {
        use vectorcraft_color::cms;

        let baseline = self.baseline.unwrap_or(800);
        let working = cms::working_settings();
        let profiles_generation = cms::profiles_generation();
        if self.palette_colors.as_ref().is_some_and(|cache| {
            cache.revision == self.revision
                && cache.sequence == self.sequence
                && cache.baseline == baseline
                && cache.layers == self.features.layers
                && cache.working == working
                && cache.profiles_generation == profiles_generation
        }) {
            return;
        }
        let (colors, error) = match vectorcraft_engine::font_export::color_layer_palette_colors(doc, &self.sequence, baseline, &self.features) {
            Ok(colors) => (colors, None),
            Err(error) => (self.features.layer_colors(), Some(error)),
        };
        self.palette_colors = Some(PaletteColors {
            revision: self.revision,
            sequence: self.sequence.clone(),
            baseline,
            layers: self.features.layers.clone(),
            working,
            profiles_generation,
            colors,
            error,
        });
    }

    fn feature_file_params(&self) -> serde_json::Value {
        serde_json::json!({
            "sequence": self.sequence, "baseline": self.baseline.unwrap_or(800), "autoSpace": self.auto_space,
            "margin": self.margin, "features": self.features, "pairs": self.pairs
        })
    }

    fn import_feature_file(&self, app: &mut VectorcraftApp) -> Result<(), String> {
        const COMMAND: &str = "document.importFontFeatures";
        if !file_asks::can(app, PickKind::Open) {
            return Err("No file picker is available.".into());
        }
        clear_panel_error(app);
        let params = self.feature_file_params();
        let document = app.session.active().map(|st| (st.uid, st.revision));
        let uid = self.uid;
        let request = PickRequest::open("OpenType features").filter("OpenType Features", &["fea"]);
        let pending = file_asks::ask_reading_at_most(app, request, MAX_FONT_FEATURE_FILE_BYTES, Owner::Free, move |app, picked| {
            let result = (|| {
                if let Picked::Failed(error) = &picked {
                    return Err(error.clone());
                }
                let Some(mut input) = file_asks::open_params(&picked) else { return Ok(serde_json::Value::Null) };
                if app.session.tool_editing()
                    || app.session.active().map(|st| (st.uid, st.revision)) != document
                    || app.ui.font_studio.as_ref().filter(|s| s.open && s.uid == uid).is_none_or(|s| s.feature_file_params() != params)
                {
                    return Err("The font project changed. Import the feature file again.".into());
                }
                input.extend(params.as_object().ok_or("Missing feature file settings.")?.clone());
                let result = app.run(COMMAND, input.into())?;
                let features = serde_json::from_value(result["features"].clone()).map_err(|e| e.to_string())?;
                let pairs = result["pairs"].as_str().ok_or("Missing kerning pairs.")?.to_owned();
                let studio = app.ui.font_studio.as_mut().ok_or("The font project closed.")?;
                studio.features = features;
                studio.pairs = pairs;
                studio.preview = None;
                studio.spacing = None;
                studio.checked_format = None;
                studio.suggestion = None;
                studio.clear_specimen_notice();
                Ok(result)
            })();
            if let Err(error) = &result {
                show_import_in_panel(app, COMMAND, error);
            }
            result
        });
        if pending.is_null() {
            return Err("No file picker is available.".into());
        }
        Ok(())
    }

    fn export_feature_file(&self, app: &mut VectorcraftApp) -> Result<(), String> {
        const COMMAND: &str = "document.exportFontFeatures";
        clear_panel_error(app);
        let mut params = self.feature_file_params();
        let result = app.run(COMMAND, params.clone())?;
        let source = result["source"].as_str().ok_or("Missing feature file text.")?;
        let request =
            PickRequest::save("OpenType features").file_name("features.fea").suggested_extension("fea").filter("OpenType Features", &["fea"]);
        if app.files_host().files().browser_saves() {
            file_asks::save_with_failures(app, request, source.as_bytes().to_vec(), Owner::Free, |app, picked| {
                if let Picked::Failed(error) = picked {
                    show_in_panel(app, COMMAND, export_name("fea"), &error);
                    return Err(error);
                }
                Ok(serde_json::Value::Null)
            });
        } else {
            let document = app.session.active().map(|st| (st.uid, st.revision));
            crate::io::save::ask_save_path(
                app,
                request,
                Owner::Document,
                ("fea".to_string(), |_| false),
                |path| path.to_str().map(str::to_owned).ok_or_else(|| "Choose a Unicode file name.".into()),
                Some(|app: &mut VectorcraftApp, error: &str| show_in_panel(app, COMMAND, export_name("fea"), error)),
                move |app, path| {
                    if app.session.tool_editing() || app.session.active().map(|st| (st.uid, st.revision)) != document {
                        return Err("The font project changed. Export the feature file again.".into());
                    }
                    params["path"] = path.into();
                    app.run(COMMAND, params)
                },
            );
        }
        Ok(())
    }

    fn store(&mut self, session: &mut vectorcraft_engine::Session) -> Result<(), String> {
        let mut value = serde_json::to_value(&*self).map_err(|e| e.to_string())?;
        value["baseline"] = self.baseline.unwrap_or(800).into();
        session.execute("document.setFontSettings", &value).map(|_| ()).map_err(|e| match e {
            vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
            other => other.to_string(),
        })?;
        self.saved = session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned();
        self.assign_use_names = false;
        Ok(())
    }

    /// Clears the size notice and drops the specimen export that may still report its sizes.
    fn clear_specimen_notice(&mut self) {
        self.specimen_sizes = None;
        self.specimen_export = None;
    }

    fn perform_action(&mut self, app: &mut VectorcraftApp, action: &str) {
        self.error.clear();
        self.suggestion = None;
        // Each export clears the previous size notice and save error before validation.
        if matches!(action, "ttf" | "otf" | "woff" | "woff2" | "svg" | "ufoz" | "png" | "csv" | "pdf" | "web" | "ttc" | "otc") {
            self.clear_specimen_notice();
            clear_panel_error(app);
        }
        if action == "pdf" {
            app.ui.font_specimen_exports += 1;
            self.specimen_export = Some(app.ui.font_specimen_exports);
        }
        if matches!(action, "import" | "browse") {
            clear_panel_error(app);
            app.ui.font_import_error = self.build(app, action).err();
            return;
        }
        let result = match action {
            "settings" => self.store(&mut app.session),
            "metric-link-set" => self.set_metric_link(&mut app.session),
            "metric-link-update" => self.update_metric_links(&mut app.session, self.features.clone()),
            _ => self.build(app, action),
        };
        if let Err(error) = result {
            self.error = error;
        }
    }

    fn metric_link_params(&self, features: &Features) -> serde_json::Value {
        serde_json::json!({
            "sequence": self.sequence, "baseline": self.baseline.unwrap_or(800), "autoSpace": self.auto_space,
            "margin": self.margin, "features": features
        })
    }

    fn update_metric_links(&mut self, session: &mut vectorcraft_engine::Session, features: Features) -> Result<(), String> {
        let params = self.metric_link_params(&features);
        let result = session.execute("document.updateLinkedFontMetrics", &params).map_err(|error| match error {
            vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
            other => other.to_string(),
        })?;
        self.features = serde_json::from_value(result["features"].clone()).map_err(|error| error.to_string())?;
        self.suggestion = None;
        self.preview = None;
        self.spacing = None;
        self.mapped.clear();
        self.checked_format = None;
        self.audit = None;
        self.master_view.clear();
        self.clear_specimen_notice();
        Ok(())
    }

    fn set_metric_link(&mut self, session: &mut vectorcraft_engine::Session) -> Result<(), String> {
        let mut target = self.metric_character.chars();
        let ch = target.next().filter(|_| target.next().is_none()).ok_or("Enter one mapped target character.")?;
        let mut features = self.features.clone();
        let links = features.glyph_metric_links.entry(ch).or_default();
        let source = self.metric_link_source_kind.unwrap_or(Metric::Advance);
        let link = MetricLink {
            glyph: self.metric_link_source.clone(),
            metric: source,
            scale: self.metric_link_scale.unwrap_or(1.0),
            offset: f64::from(self.metric_link_offset),
        };
        match self.metric_link_target.unwrap_or(Metric::Advance) {
            Metric::Advance => links.advance = Some(link),
            Metric::Left => links.left = Some(link),
            Metric::Right => links.right = Some(link),
        }
        self.update_metric_links(session, features)
    }

    fn set_custom_metrics(&mut self, doc: &vectorcraft_doc::Document) -> Result<(), String> {
        let mut chars = self.metric_character.chars();
        let ch = chars.next().filter(|_| chars.next().is_none()).ok_or("Enter one mapped character.")?;
        if self.features.glyph_metrics.contains_key(&ch) {
            return Err("Metrics already set for this character. Edit or reset them below.".into());
        }
        let glyphs =
            collect_for_metric_defaults(doc, &self.sequence, self.baseline.unwrap_or(800), self.auto_space, self.margin, &self.features, ch)?;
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
        if ext == "fea-import" {
            return self.import_feature_file(app);
        }
        if ext == "fea-export" {
            return self.export_feature_file(app);
        }
        if ext == "csv" && app.files_host().files().browser_saves() {
            let rows = self.spacing.as_deref().ok_or("Generate the spacing proof before saving it.")?;
            clear_panel_error(app);
            // A failed browser save also shows in the panel, which stays readable when the status bar is hidden.
            file_asks::save_with_failures(app, spacing_csv_request(), spacing_csv(rows), Owner::Free, |app, picked| {
                let Picked::Failed(error) = picked else { return Ok(serde_json::Value::Null) };
                show_in_panel(app, "document.exportFont", export_name("csv"), &error);
                Err(error)
            });
            return Ok(());
        }
        if ext == "png" {
            validate_png_sample(&self.sample)?;
        }
        if ext == "pdf" {
            check_sample_limits(&self.sample)?;
        }
        if ext == "web" {
            validate_web_sample(&self.sample)?;
        }
        if matches!(ext, "import" | "browse") {
            let browse = ext == "browse";
            let characters = self.import_characters.clone();
            if !browse && (characters.is_empty() || characters.chars().take(257).count() > 256) {
                return Err("Enter 1 to 256 characters to import.".into());
            }
            if !file_asks::can(app, PickKind::Open) {
                return Err("No file picker is available.".into());
            }
            let request = PickRequest::open("font outlines").filter("Font", &["ttf", "otf", "woff", "woff2", "ttc", "otc"]);
            let limit = vectorcraft_engine::font_export::MAX_FONT_IMPORT_BYTES;
            app.ui.font_import_collection = None;
            app.ui.font_import_coverage = None;
            let ticket = std::sync::Arc::new(());
            app.ui.font_import_pick = Some(ticket.clone());
            let pending = file_asks::ask_reading_at_most(app, request, limit, Owner::Free, move |app, picked| {
                if !app.ui.font_import_pick.as_ref().is_some_and(|current| std::sync::Arc::ptr_eq(current, &ticket)) {
                    return Ok(serde_json::Value::Null);
                }
                app.ui.font_import_pick = None;
                if !app.ui.font_studio.as_ref().is_some_and(|studio| studio.open) {
                    return Ok(serde_json::Value::Null);
                }
                let result = if browse { browse_picked_font(app, picked) } else { import_picked_font(app, &characters, picked) };
                if let Err(error) = &result
                    && app.ui.font_studio.as_ref().is_some_and(|studio| studio.open)
                {
                    clear_panel_error(app);
                    app.ui.font_import_error = Some(error.clone());
                }
                result
            });
            if pending.is_null() {
                app.ui.font_import_pick = None;
                return Err("No file picker is available.".into());
            }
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
                self.spacing = None;
                self.checked_format = None;
            }
            return Ok(());
        }
        if ext == "kern-group" {
            let params = serde_json::json!({"left": self.kern_left, "right": self.kern_right, "adjustment": self.kern_delta,
                "pairs": self.pairs, "sequence": self.sequence});
            let result = app.session.execute("document.groupKerning", &params).map_err(|e| match e {
                vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
                other => other.to_string(),
            })?;
            let pairs = result["pairs"].as_str().ok_or("Missing kerning pairs.")?;
            if pairs != self.pairs {
                self.pairs = pairs.to_owned();
                self.preview = None;
                self.spacing = None;
                self.checked_format = None;
            }
            return Ok(());
        }
        if matches!(ext, "audit" | "master-view") {
            self.audit = None;
            self.audit_announce = false;
            let inspect_master = ext == "master-view";
            if inspect_master {
                self.master_view.clear();
            }
            let mut params = serde_json::json!({
                "sequence": self.sequence, "baseline": self.baseline.unwrap_or(800), "autoSpace": self.auto_space, "margin": self.margin,
                "features": {
                    "weightMasters": self.features.weight_masters,
                    "intermediateMasters": self.features.intermediate_masters,
                    "glyphMetrics": self.features.glyph_metrics,
                    "components": self.features.components,
                    "baseAnchors": self.features.base_anchors,
                    "markAnchors": self.features.mark_anchors,
                    "trueTypeBearings": self.features.true_type_bearings,
                    "variationSequences": self.features.variation_sequences
                }
            });
            if inspect_master {
                params["masterCharacter"] = serde_json::json!(self.master_view.character);
                if let Some(source) = self.master_view.source.take() {
                    params["masterSource"] = serde_json::json!(source);
                }
            }
            let result = app.session.execute("document.auditFontOutlines", &params).map_err(|e| match e {
                vectorcraft_engine::EngineError::BadParams { msg, .. } => msg,
                other => other.to_string(),
            })?;
            // The command lays the document out in the current fonts first, which can change its revision.
            let revision = app.session.active().map(|st| st.revision).unwrap_or_default();
            if let Some(view) = result.get("masterCompatibility") {
                self.master_view.set(revision, serde_json::from_value(view.clone()).map_err(|e| e.to_string())?);
            }
            self.audit = Some((revision, serde_json::from_value(result).map_err(|e| e.to_string())?));
            self.audit_announce = true;
            self.audit_page = 0;
            return Ok(());
        }
        if matches!(ext, "ttc" | "otc") {
            return self.save_collection(app, ext);
        }
        let doc = &app.session.active().ok_or("Open a document first.")?.doc;
        let mut letters = collect_with_metrics(doc, &self.sequence, self.baseline.unwrap_or(800), self.auto_space, self.margin, &self.features, ext)?;
        self.features.apply(&mut letters)?;
        vectorcraft_engine::font_export::validate(&letters, &self.family, &self.pairs)?;
        self.mapped = letters.keys().take(80).collect();
        if ext.is_empty() || ext == "spacing" {
            let bytes = export(&letters, &self.family, &self.pairs, "ttf")?;
            let sample = if self.sample.is_empty() { &self.mapped } else { &self.sample };
            let image = vectorcraft_engine::font_export::proof_sample(&bytes, sample, &letters, &self.features)?;
            let width = image.width() as usize;
            if ext == "spacing" {
                self.spacing = Some(vectorcraft_engine::font_export::spacing_proof(&bytes, sample, &letters, &self.features)?);
            }
            self.preview =
                Some(image.data().chunks(width * 180 * 4).map(|row| egui::ColorImage::from_rgba_premultiplied([width, 180], row).into()).collect());
            return Ok(());
        }
        if ext == "validate" {
            export(&letters, &self.family, &self.pairs, "ttf")?;
            self.checked_format = Some("TTF");
            return Ok(());
        }
        self.save_font(app, ext, &letters)
    }

    fn save_font(&self, app: &mut VectorcraftApp, ext: &str, letters: &Letters) -> Result<(), String> {
        letters.check_format(ext)?;
        let request = if ext == "png" {
            PickRequest::save("font proof").file_name("font-proof.png").filter("PNG Image", &["png"])
        } else if ext == "pdf" {
            PickRequest::save("font specimen").file_name(format!("{}-specimen.pdf", self.family.trim())).filter("PDF", &["pdf"])
        } else if ext == "csv" {
            spacing_csv_request()
        } else if ext == "web" {
            let style = self.features.style.label().replace(' ', "");
            PickRequest::save("web font package")
                .file_name(format!("{}-{style}-web.zip", self.family.trim()))
                .suggested_extension("zip")
                .filter("ZIP Archive", &["zip"])
        } else {
            let style = self.features.style.label().replace(' ', "");
            PickRequest::save("font").file_name(format!("{}-{style}.{ext}", self.family.trim())).filter("Font", &[ext])
        };
        clear_panel_error(app);
        let command = if ext == "pdf" { SPECIMEN_COMMAND } else { "document.exportFont" };
        let label = export_name(ext);
        let exporting = app.session.active().map(|st| st.uid);
        let specimen_export = self.specimen_export;
        if app.files_host().files().browser_saves() {
            let mut specimen_sizes = None;
            let (bytes, warnings) = if ext == "png" {
                let bytes = export_for_session(&app.session, letters, &self.family, &self.pairs, "ttf")?;
                let sample = if self.sample.is_empty() { &self.mapped } else { &self.sample };
                let image = vectorcraft_engine::font_export::proof_sample(&bytes, sample, letters, &self.features)?;
                (image.encode_png().map_err(|e| e.to_string())?, Vec::new())
            } else if ext == "pdf" {
                let pdf = specimen(letters, &self.family, &self.pairs, &self.sample, &self.features, None)?;
                specimen_sizes = Some(pdf.sizes);
                (pdf.bytes, Vec::new())
            } else if ext == "web" {
                let sample = if self.sample.is_empty() { &self.mapped } else { &self.sample };
                (web_package_for_session(&app.session, letters, &self.family, &self.pairs, sample)?, Vec::new())
            } else {
                vectorcraft_engine::font_export::export_with_warnings_for_session(&app.session, letters, &self.family, &self.pairs, ext)?
            };
            let uid = self.uid;
            // The bytes are already built, so the save does not depend on the active drawing.
            file_asks::save_with_failures(app, request, bytes, Owner::Free, move |app, picked| {
                if let Picked::Failed(error) = picked {
                    show_in_panel(app, command, label, &error);
                    return Err(error);
                }
                if matches!(picked, Picked::Saved { .. } | Picked::Downloaded(_))
                    && let Some(sizes) = specimen_sizes
                {
                    record_specimen_sizes(app, uid, specimen_export, sizes);
                }
                show_export_warnings(app, exporting, warnings);
                Ok(serde_json::Value::Null)
            });
        } else {
            let mut params = serde_json::json!({"format":ext,"family":self.family,"sequence":self.sequence,"baseline":self.baseline.unwrap_or(800),"pairs":self.pairs});
            params["autoSpace"] = self.auto_space.into();
            params["margin"] = self.margin.into();
            params["features"] = serde_json::to_value(&self.features).map_err(|e| e.to_string())?;
            if matches!(ext, "png" | "pdf" | "csv" | "web") {
                let sample = if ext == "csv" && self.sample.is_empty() { &self.mapped } else { &self.sample };
                params["sample"] = sample.clone().into();
            }
            if command == SPECIMEN_COMMAND {
                params.as_object_mut().map(|params| params.remove("format"));
            }
            let uid = self.uid;
            let document = app.session.active().map(|st| (st.uid, st.revision));
            crate::io::save::ask_save_path(
                app,
                request,
                Owner::Document,
                (if ext == "web" { "zip" } else { ext }.to_string(), |_| false),
                |path| path.to_str().map(str::to_owned).ok_or_else(|| "Choose a Unicode file name.".into()),
                Some(move |app: &mut VectorcraftApp, error: &str| show_in_panel(app, command, label, error)),
                move |app, path| {
                    if app.session.tool_editing() {
                        return Err("Finish the current tool edit before working with the font.".into());
                    }
                    if app.session.active().map(|st| (st.uid, st.revision)) != document {
                        return Err("The document changed. Export the font again.".into());
                    }
                    params["path"] = path.into();
                    let result = app.run(command, params)?;
                    if command == SPECIMEN_COMMAND
                        && let Some(sizes) = result["sizes"].as_array().and_then(|sizes| sizes.iter().map(serde_json::Value::as_f64).collect())
                    {
                        record_specimen_sizes(app, uid, specimen_export, sizes);
                    }
                    let warnings = result["warnings"].as_array().map(Vec::as_slice).unwrap_or_default();
                    show_export_warnings(app, exporting, warnings.iter().filter_map(serde_json::Value::as_str));
                    Ok(result)
                },
            );
        }
        Ok(())
    }

    /// Whether the editor's settings that the exported faces use match the settings saved in the
    /// drawing. The proof sample text is not compared.
    fn draft_saved(&self) -> bool {
        let normalized = |studio: &Studio| {
            serde_json::to_value(studio).ok().map(|mut value| {
                value["baseline"] = studio.baseline.unwrap_or(800).into();
                value["sample"] = serde_json::Value::Null;
                value
            })
        };
        let saved = self.saved.clone().and_then(|value| serde_json::from_value::<Studio>(value).ok());
        saved.is_some_and(|saved| normalized(&saved) == normalized(self))
    }

    /// Exports the open drawings of this family, with their saved settings, as one TTC or OTC file.
    fn save_collection(&self, app: &mut VectorcraftApp, ext: &str) -> Result<(), String> {
        if !self.draft_saved() {
            return Err("Save Settings before exporting a family collection.".into());
        }
        let (documents, styles) = collection_documents(&app.session, ext, None)?;
        // The other members keep their editor settings in drafts while another drawing is active.
        for (&index, &style) in documents.iter().zip(&styles) {
            let Some(st) = app.session.documents().get(index) else { continue };
            let unsaved =
                app.ui.font_drafts.get(&st.uid).is_some_and(|draft| draft.saved.as_ref() == st.doc.unknown.get(KEY) && !draft.draft_saved());
            if unsaved {
                return Err(format!("Save Settings before exporting a family collection.\n{}", face_detail(style)));
            }
        }
        let request = PickRequest::save("font collection")
            .file_name(format!("{}.{ext}", vectorcraft_engine::cmd::library::file_stem_for(&self.family)))
            .suggested_extension(ext)
            .filter("Font Collection", &[ext]);
        clear_panel_error(app);
        let command = "document.exportFontCollection";
        let export = export_name(ext);
        if app.files_host().files().browser_saves() {
            let collection = export_collection(&app.session, ext, None)?;
            // A failed save also shows in the panel, which stays readable when the status bar is hidden.
            file_asks::save_with_failures(app, request, collection.bytes, Owner::Free, move |app, picked| {
                let Picked::Failed(error) = picked else { return Ok(serde_json::Value::Null) };
                show_in_panel(app, command, export, &error);
                Err(error)
            });
            return Ok(());
        }
        // The command compiles the faces once the destination is chosen.
        // Each member by UID, with its Revert counter and revision, so closing another tab does not
        // cancel the export and closing, reverting or editing a member does.
        let opened: Vec<_> =
            documents.iter().filter_map(|&index| app.session.documents().get(index).map(|st| (st.uid, st.reverts, st.revision))).collect();
        let members = move |app: &VectorcraftApp| -> Option<Vec<usize>> {
            opened.iter().map(|&stamp| app.session.documents().iter().position(|st| (st.uid, st.reverts, st.revision) == stamp)).collect()
        };
        let format = ext.to_owned();
        // The collection names its drawings, so the request outlives a change of the active drawing.
        file_asks::ask_with_picker_failures(app, request, Owner::Free, move |app, picked| {
            if let Picked::Failed(error) = picked {
                show_in_panel(app, command, export, &error);
                return Err(error);
            }
            let Some(path) = picked.first_path() else { return Ok(serde_json::Value::Null) };
            let result = if app.session.tool_editing() {
                Err("Finish the current tool edit before working with the font.".into())
            } else {
                match (members(app), path.to_str()) {
                    (None, _) => Err("The drawings changed. Export the family collection again.".into()),
                    (Some(_), None) => Err("Choose a Unicode file name.".into()),
                    (Some(documents), Some(path)) => app.run(command, serde_json::json!({"format":format,"documents":documents,"path":path})),
                }
            };
            if let Err(error) = &result {
                show_in_panel(app, command, export, error);
            }
            result
        });
        Ok(())
    }
}

/// The English name the panel gives the export that the action `ext` saves.
fn export_name(ext: &str) -> &'static str {
    match ext {
        "ttf" => tl_later!("TTF font"),
        "otf" => tl_later!("OTF font"),
        "woff" => tl_later!("WOFF font"),
        "woff2" => tl_later!("WOFF2 font"),
        "svg" => tl_later!("SVG font"),
        "ufoz" => tl_later!("UFOZ font source"),
        "png" => tl_later!("PNG proof"),
        "csv" => tl_later!("CSV spacing proof"),
        "pdf" => tl_later!("PDF specimen"),
        "web" => tl_later!("Web font package"),
        "ttc" => tl_later!("TTC collection"),
        "otc" => tl_later!("OTC collection"),
        "fea" => tl_later!("OpenType features"),
        _ => tl_later!("Font"),
    }
}

/// Shows the error of the save named `export` in the open Create Font panel.
fn show_in_panel(app: &mut VectorcraftApp, command: &str, export: &'static str, error: &str) {
    show_panel_error(app, command, Some(export), error);
}

/// Shows an import error, which names no export, in the open Create Font panel.
fn show_import_in_panel(app: &mut VectorcraftApp, command: &str, error: &str) {
    show_panel_error(app, command, None, error);
}

/// Shows `error` with the name of its `export`, if any, and scrolls it into view in the open Create Font panel. The
/// message leaves out the command's parameter-error prefix so the panel can translate it. Cancellation stays silent.
fn show_panel_error(app: &mut VectorcraftApp, command: &str, export: Option<&'static str>, error: &str) {
    if error != "cancelled" && app.ui.font_studio.as_ref().is_some_and(|studio| studio.open) {
        let prefix = vectorcraft_engine::EngineError::BadParams { cmd: command.into(), msg: String::new() }.to_string();
        app.ui.font_import_error = Some(error.strip_prefix(prefix.as_str()).unwrap_or(error).to_owned());
        app.ui.font_import_error_export = export;
        app.ui.scroll_to_font_import_error = true;
    }
}

/// Removes the Create Font panel's error together with the name of its export and any scroll to it.
fn clear_panel_error(app: &mut VectorcraftApp) {
    app.ui.font_import_error = None;
    app.ui.font_import_error_export = None;
    app.ui.scroll_to_font_import_error = false;
}

/// The panel's text for `error`, led by the name of the failed export when `export` gives one.
fn panel_error_text(lang: crate::i18n::Lang, export: Option<&str>, error: &str) -> String {
    let error = error_text(lang, error);
    match export {
        Some(export) => {
            let template = crate::i18n::tr(lang, tl_later!("{export} export failed: {error}"));
            template.replace("{export}", crate::i18n::tr(lang, export)).replace("{error}", &error)
        }
        None => error,
    }
}

/// Shows the `sizes` that specimen export number `export` used, unless a later export or a settings change in the window
/// dropped that export.
fn record_specimen_sizes(app: &mut VectorcraftApp, uid: Option<u64>, export: Option<u64>, sizes: Vec<f64>) {
    let studio = app.ui.font_studio.as_mut().filter(|s| s.uid == uid).or_else(|| uid.and_then(|uid| app.ui.font_drafts.get_mut(&uid)));
    if let Some(studio) = studio.filter(|studio| studio.specimen_export == export) {
        studio.specimen_sizes = (sizes.len() < DEFAULT_SIZES.len()).then_some(sizes);
    }
}

/// The notice naming the sizes a specimen uses and the default sizes it left out.
fn specimen_size_notice(lang: crate::i18n::Lang, used: &[f64]) -> Option<String> {
    let tr = |v: &'static str| crate::i18n::tr(lang, v);
    let list = |sizes: &[f64]| {
        let (last, rest) = sizes.split_last()?;
        let last = last.to_string();
        if rest.is_empty() {
            return Some(last);
        }
        let first = rest.iter().map(f64::to_string).collect::<Vec<_>>().join(", ");
        Some(tr("{first} and {last}").replace("{first}", &first).replace("{last}", &last))
    };
    let skipped: Vec<_> = DEFAULT_SIZES.into_iter().filter(|size| !used.contains(size)).collect();
    let sizes = list(used)?;
    let skipped = list(&skipped)?;
    Some(tr("The specimen uses {sizes} pt. {skipped} pt did not fit the sample.").replace("{sizes}", &sizes).replace("{skipped}", &skipped))
}

/// Shows what a saved export left out in the status bar and keeps it for the exporting drawing's
/// Create Font panel. A save without warnings clears that drawing's earlier export warnings, and
/// the status bar's export warning while the status bar still shows it.
fn show_export_warnings<'a>(app: &mut VectorcraftApp, uid: Option<u64>, warnings: impl IntoIterator<Item = &'a str>) {
    let warnings: Vec<_> = warnings.into_iter().collect();
    if warnings.is_empty() {
        let left = app.ui.font_export_status.take();
        crate::io::clear_notes_left(app, left);
    } else {
        app.status_with_command_warnings(&warnings);
        app.ui.font_export_status = Some((app.ui.status.clone(), app.ui.status_sets));
    }
    let Some(uid) = uid else { return };
    if warnings.is_empty() {
        app.ui.font_export_warnings.remove(&uid);
    } else {
        app.ui.font_export_warnings.insert(uid, warnings.into_iter().map(str::to_owned).collect());
    }
}

fn spacing_csv_request() -> PickRequest {
    PickRequest::save("font spacing proof").file_name("font-spacing.csv").suggested_extension("csv").filter("CSV", &["csv"])
}

fn browse_picked_font(app: &mut VectorcraftApp, picked: Picked) -> Result<serde_json::Value, String> {
    use vectorcraft_engine::FontOutlineBrowse;
    let (font, import) = match picked {
        Picked::Failed(error) => {
            let limit = vectorcraft_engine::font_export::MAX_FONT_IMPORT_BYTES;
            return Err(if error.starts_with(&format!("Choose a file no larger than {limit} bytes.")) {
                "Choose a font file of at most 32 MiB.".into()
            } else {
                error
            });
        }
        Picked::Contents(files) => {
            let Some((name, bytes)) = files.into_iter().next() else { return Ok(serde_json::Value::Null) };
            (FontOutlineBrowse::from_captured(name, bytes).map_err(|error| error.to_string())?, CoverageImport::Inline)
        }
        picked @ Picked::Paths(_) => {
            let Some(params) = file_asks::open_params(&picked) else { return Ok(serde_json::Value::Null) };
            let font = FontOutlineBrowse::read(&params.into()).map_err(|error| error.to_string())?;
            let import = if let Some(hash) = font.collection_sha256() {
                // The existing native collection chooser captures the chosen path and verifies its
                // collection identity during import. The coverage must describe that same file.
                import_picked_font(app, "", picked)?;
                let collection = app.ui.font_import_collection.take().ok_or("Could not list the font collection's faces.")?;
                if collection.params.get("collectionSha256").and_then(serde_json::Value::as_str) != Some(hash.as_str()) {
                    return Err("The selected font collection changed. Choose it again.".into());
                }
                CoverageImport::NativeCollection(collection)
            } else {
                CoverageImport::NativeStandalone
            };
            (font, import)
        }
        _ => return Ok(serde_json::Value::Null),
    };
    app.ui.font_import_coverage = Some(PendingFontCoverage::new(font, import)?);
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    Ok(serde_json::Value::Null)
}

fn import_picked_font(app: &mut VectorcraftApp, characters: &str, picked: Picked) -> Result<serde_json::Value, String> {
    let limit = vectorcraft_engine::font_export::MAX_FONT_IMPORT_BYTES;
    if let Picked::Failed(error) = picked {
        // The browser picker refuses a file over the read limit before reading it, with its own English sentence.
        if error.starts_with(&format!("Choose a file no larger than {limit} bytes.")) {
            return Err("Choose a font file of at most 32 MiB.".into());
        }
        return Err(error);
    }
    if let Picked::Contents(files) = &picked
        && files.first().is_some_and(|(_, bytes)| bytes.len() > limit)
    {
        return Err("Choose a font file of at most 32 MiB.".into());
    }
    let Some(mut params) = file_asks::open_params(&picked) else { return Ok(serde_json::Value::Null) };
    let may_be_collection = match &picked {
        Picked::Contents(files) => files.first().is_some_and(|(_, bytes)| bytes.starts_with(b"ttcf")),
        _ => true,
    };
    if may_be_collection {
        let listed = app.run("document.fontCollectionFaces", serde_json::Value::Object(params.clone()))?;
        if listed["collection"] == true {
            let faces = serde_json::from_value(listed["faces"].clone()).map_err(|_| "Could not list the font collection's faces.")?;
            let hash = listed["sha256"].as_str().ok_or("Could not read the font collection.")?;
            params.insert("characters".into(), characters.into());
            params.insert("collectionSha256".into(), hash.into());
            // The picker belongs to the modeless Create Font window. If it closed, there is no
            // longer a place to ask the user to choose a face.
            if app.ui.font_studio.as_ref().is_some_and(|studio| studio.open) {
                app.ui.font_import_collection = Some(PendingCollection {
                    params: std::sync::Arc::new(params),
                    faces,
                    selected: None,
                    scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
                    automated: app.automation_asked(),
                });
                if let Some(ctx) = &app.ui_ctx {
                    ctx.request_repaint();
                }
            }
            return Ok(serde_json::Value::Null);
        }
    }
    params.insert("characters".into(), characters.into());
    import_font_params(app, params)
}

fn import_font_params(app: &mut VectorcraftApp, params: serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value, String> {
    let result = app.run("document.importFontOutlines", params.into())?;
    if let Some(warning) = result["warning"].as_str() {
        let warning = crate::i18n::tr(app.ui_language(), warning).to_owned();
        app.status(warning);
    }
    Ok(result)
}

fn choose_collection_face(ui: &mut egui::Ui, pending: &mut PendingCollection, lang: crate::i18n::Lang) -> Option<bool> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    if let Some(characters) = pending.params.get("characters").and_then(serde_json::Value::as_str) {
        ui.label(format!("{}: {characters}", tr("Characters to import")));
    }
    let mut entries = vec![Entry::new(None, tr("Choose a face").to_owned())];
    entries.extend(pending.faces.iter().map(|face| {
        let family = face.family.as_deref().unwrap_or_else(|| tr("Unknown family"));
        let style = face.style.as_deref().unwrap_or_else(|| tr("Unknown style"));
        let format = face.format.as_deref().unwrap_or_else(|| tr("Unsupported outlines"));
        let label = format!("{} — {} ({}, {})", family, style, face.index + 1, format);
        Entry::new(Some(face.index), label).enabled(face.format.is_some())
    }));
    let faces = Select::new(tr("Font collection face"), Bind::given(pending.selected), &entries);
    if let Some(&choice) = fitted_select(ui, faces).show(ui).events.committed() {
        pending.selected = choice;
    }
    ui.horizontal_wrapped(|ui| {
        if Button::new(tr("Import selected face")).enabled(pending.selected.is_some()).show(ui).clicked() {
            Some(true)
        } else if Button::new(tr("Cancel")).show(ui).clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

fn choose_font_characters(ui: &mut egui::Ui, pending: &mut PendingFontCoverage, lang: crate::i18n::Lang) -> Option<bool> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    ui.label(pending.font.name());
    if let Some(faces) = pending.font.faces() {
        let mut entries = vec![Entry::new(None, tr("Choose a face").to_owned())];
        entries.extend(faces.iter().map(|face| {
            let family = face.family.as_deref().unwrap_or_else(|| tr("Unknown family"));
            let style = face.style.as_deref().unwrap_or_else(|| tr("Unknown style"));
            let format = face.sfnt_format.map(|format| format.extension()).unwrap_or_else(|| tr("Unsupported outlines"));
            Entry::new(Some(face.index), format!("{family} — {style} ({}, {format})", face.index + 1)).enabled(face.sfnt_format.is_some())
        }));
        let faces = Select::new(tr("Font collection face"), Bind::given(pending.face), &entries);
        if let Some(&face) = fitted_select(ui, faces).show(ui).events.committed()
            && face != pending.face
        {
            pending.select_face(face);
        }
    }
    if let Some(error) = &pending.error {
        show_error(ui, lang, error);
    }
    show_coverage_page(ui, pending, lang);
    let import_label = if matches!(&pending.import, CoverageImport::NativeStandalone) {
        ui.label(tr("The selected characters will be entered for outline import. Choose the font file again to import them."));
        tr("Choose font for import")
    } else {
        tr("Import selected characters")
    };
    ui.horizontal_wrapped(|ui| {
        if Button::new(import_label).enabled(pending.face.is_some() && !pending.chosen.is_empty()).show(ui).clicked() {
            Some(true)
        } else if Button::new(tr("Cancel")).show(ui).clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

/// The header of a section of the dialog. A long title wraps to the width of the dialog; the plain text of an egui
/// collapsing header never wraps, and in a narrow dialog it would widen the body past the view.
fn section_header(ui: &egui::Ui, title: &str) -> egui::CollapsingHeader {
    let width = ui.available_width() - ui.spacing().indent - ui.spacing().button_padding.x;
    let title = egui::WidgetText::from(title).into_galley(ui, Some(egui::TextWrapMode::Wrap), width, egui::TextStyle::Button);
    egui::CollapsingHeader::new(title)
}

/// A closed section with [`section_header`] over `body`.
fn section<R>(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui) -> R) {
    section_header(ui, title).show(ui, body);
}

/// The least width a drag gives the dialog, in points; a narrower window still shows the dialog at the window's width.
/// The dialog keeps its height when a drag narrows it, and under this width the wrapped rows push the open sections
/// below its bottom edge.
const LEAST_DIALOG_WIDTH: f32 = 400.;

/// The width under which a select with long entries takes the width of its dialog and cuts a longer face.
const NARROW_SELECT: f32 = 360.;

/// `select`, as wide as its widest entry, or as the dialog in a narrow dialog: an entry can hold a font's or a set's name.
fn fitted_select<'a, T: craft::behavior::Value>(ui: &egui::Ui, select: Select<'a, T>) -> Select<'a, T> {
    if ui.available_width() < NARROW_SELECT { select.sizing(Sizing::FillWidth) } else { select }
}

/// Shows [`slider_in_row`] on a row of its own.
fn captioned_slider<N: egui::emath::Numeric>(ui: &mut egui::Ui, value: &mut N, range: std::ops::RangeInclusive<N>, caption: &str) -> bool {
    ui.horizontal_wrapped(|ui| slider_in_row(ui, value, range, caption)).inner
}

/// Adds a slider, its number field and `caption`, which names both, to a wrapping row, and returns whether the value
/// changed: a step past an end of the range leaves the value and is no change. The caption wraps to the width of the
/// dialog; the text of an egui slider never wraps, and in a narrow dialog it would widen the body past the view.
fn slider_in_row<N: egui::emath::Numeric>(ui: &mut egui::Ui, value: &mut N, range: std::ops::RangeInclusive<N>, caption: &str) -> bool {
    let before = *value;
    let rail = ui.add(egui::Slider::new(value, range.clone()).show_value(false));
    // A drag over the number changes it as fast as a drag along the rail; a key steps it by one.
    let along_rail = (range.end().to_f64() - range.start().to_f64()) / f64::from(ui.spacing().slider_width);
    let (key, dragging) =
        ui.input(|input| (input.key_pressed(egui::Key::ArrowUp) || input.key_pressed(egui::Key::ArrowDown), input.pointer.any_down()));
    let speed = if dragging && !key { along_rail } else { 1. };
    let number = ui.add(egui::DragValue::new(value).range(range.clone()).speed(speed));
    // The field limits a value it is given, not the step a key adds to it.
    if *value < *range.start() {
        *value = *range.start();
    } else if *value > *range.end() {
        *value = *range.end();
    }
    let label = ui.label(caption);
    rail.labelled_by(label.id);
    number.labelled_by(label.id);
    *value != before
}

fn show_coverage_page(ui: &mut egui::Ui, pending: &mut PendingFontCoverage, lang: crate::i18n::Lang) {
    const PAGE: usize = 24;
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let Some(coverage) = &pending.coverage else { return };
    if coverage.partial {
        ui.label(tr("This font's nominal character coverage is incomplete."));
    }
    ui.label(format!("{} {}", coverage.characters.len(), tr("mapped characters")));
    ui.label(tr("Mapped characters. Visible outlines are checked when importing."));
    let previous = pending.find.clone();
    TextField::new(tr("Find character or U+ code point"), Bind::bound(&mut pending.find)).limit(Some(32)).show(ui);
    if pending.find != previous {
        pending.find_characters();
    }
    let count = pending.characters().len();
    let pages = count.div_ceil(PAGE).max(1);
    pending.page = pending.page.min(pages - 1);
    ui.horizontal_wrapped(|ui| {
        if Button::new(tr("Previous")).enabled(pending.page > 0).show(ui).clicked() {
            pending.page -= 1;
        }
        ui.label(format!("{} / {pages}", pending.page + 1));
        if Button::new(tr("Next")).enabled(pending.page + 1 < pages).show(ui).clicked() {
            pending.page += 1;
        }
    });
    let start = pending.page * PAGE;
    let page = pending.characters()[start..(start + PAGE).min(count)].to_vec();
    egui::Grid::new("font-file-coverage").num_columns(2).show(ui, |ui| {
        for (i, ch) in page.into_iter().enumerate() {
            let allowed = !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}');
            let selected = pending.chosen.contains(&ch);
            let label = if allowed { format!("U+{:04X}  {ch}", u32::from(ch)) } else { format!("U+{:04X}", u32::from(ch)) };
            if let Some(next) = Checkbox::new(Bind::given(selected))
                .label(label)
                .id_salt(u32::from(ch))
                .enabled(allowed && (selected || pending.chosen.len() < 256))
                .show(ui)
                .value()
                .copied()
            {
                if next && !selected {
                    pending.chosen.push(ch);
                    pending.error = None;
                } else if !next && selected {
                    pending.chosen.retain(|chosen| *chosen != ch);
                    pending.error = None;
                }
            }
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} / 256 {}", pending.chosen.len(), tr("selected")));
        if Button::new(tr("Clear selection")).enabled(!pending.chosen.is_empty()).show(ui).clicked() {
            pending.chosen.clear();
            pending.error = None;
        }
    });
    if !pending.chosen.is_empty() {
        ui.label(pending.chosen.iter().collect::<String>());
    }
}

fn apply_coverage_action(app: &mut VectorcraftApp, studio: &mut Studio, ctx: &egui::Context, action: Option<bool>, open: bool) {
    let Some(import) = action else { return };
    let Some(mut pending) = app.ui.font_import_coverage.take() else { return };
    if import && open {
        clear_panel_error(app);
        let result = if app.session.tool_editing() {
            Err("Finish the current tool edit before working with the font.".into())
        } else if let Some(face) = pending.face {
            let characters: String = pending.chosen.iter().collect();
            match &pending.import {
                CoverageImport::Inline => import_font_params(app, pending.font.import_params(face, &characters)),
                CoverageImport::NativeCollection(collection) => {
                    let mut collection = collection.clone();
                    collection.selected = Some(face);
                    std::sync::Arc::make_mut(&mut collection.params).insert("characters".into(), characters.into());
                    finish_collection_import(app, collection)
                }
                CoverageImport::NativeStandalone => {
                    studio.import_characters = characters;
                    studio.perform_action(app, "import");
                    Ok(serde_json::Value::Null)
                }
            }
        } else {
            Err("Choose a face from the font collection.".into())
        };
        if let Err(error) = result {
            pending.error = Some(error);
            app.ui.font_import_coverage = Some(pending);
        }
    }
    ctx.request_repaint();
}

fn apply_collection_action(app: &mut VectorcraftApp, ctx: &egui::Context, action: Option<bool>, open: bool) {
    if let Some(import) = action {
        if let Some(pending) = app.ui.font_import_collection.take()
            && import
            && open
        {
            clear_panel_error(app);
            app.ui.font_import_error = finish_collection_import(app, pending).err();
        }
        ctx.request_repaint();
    }
}

fn finish_collection_import(app: &mut VectorcraftApp, pending: PendingCollection) -> Result<serde_json::Value, String> {
    if app.session.tool_editing() {
        return Err("Finish the current tool edit before working with the font.".into());
    }
    let chosen = pending
        .selected
        .filter(|index| pending.faces.iter().any(|face| face.index == *index && face.format.is_some()))
        .ok_or("Choose a supported face from the font collection.")?;
    let mut params = std::sync::Arc::unwrap_or_clone(pending.params);
    params.insert("faceIndex".into(), chosen.into());
    let automated = pending.automated || app.automation_asked();
    pending.scope.within_current().run(|| file_asks::as_automated(app, automated, |app| import_font_params(app, params)))
}

fn show_error(ui: &mut egui::Ui, lang: crate::i18n::Lang, error: &str) -> egui::Response {
    show_error_text(ui, error_text(lang, error))
}

fn show_error_text(ui: &mut egui::Ui, text: String) -> egui::Response {
    Notice::new(Tone::Bad, text).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui).response
}

/// Scrolls the Create Font body `ui` to the control that took the focus, starting the frame after the focus moved.
/// `pending` tracks the control until its full bounds are visible, including when an inner list scrolls it into view. A control on the
/// body's layer belongs to the body when its visible bounds lie inside the body's clip or it is fully clipped. The
/// body stops after one scroll if the control exceeds the viewport on either axis, or after an animation ends with
/// no change in the control's full or visible bounds. Only the painted pass updates `pending` and scrolls.
fn reveal_focused(ui: &mut egui::Ui, pending: &mut Option<FocusReveal>) {
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id));
    let Some(control) = focused.filter(|control| {
        control.layer_id == ui.layer_id() && (!control.interact_rect.is_positive() || ui.clip_rect().contains_rect(control.interact_rect))
    }) else {
        *pending = None;
        return;
    };
    if control.gained_focus() {
        *pending = Some(FocusReveal { id: control.id, last_attempt: None });
        ctx.request_repaint();
        return;
    }
    let Some(reveal) = pending.as_mut().filter(|reveal| reveal.id == control.id) else {
        *pending = None;
        return;
    };
    let (rect, visible) = (control.rect, control.interact_rect);
    if visible.contains_rect(rect.shrink(0.5)) {
        *pending = None;
        return;
    }
    let (now, dt) = ctx.input(|input| (input.time, f64::from(input.unstable_dt)));
    if let Some(last) = &reveal.last_attempt
        && (last.rect, last.visible) == (rect, visible)
    {
        // Check again after the animation if the control's full and visible bounds are unchanged.
        if now - dt <= last.settles_at {
            ctx.request_repaint_after_secs((last.settles_at - now).max(0.) as f32);
        } else {
            *pending = None;
        }
        return;
    }
    ui.scroll_to_rect(rect, None);
    if rect.width() > ui.clip_rect().width() || rect.height() > ui.clip_rect().height() {
        *pending = None;
    } else {
        let settles_at = now + f64::from(ui.style().scroll_animation.duration.max);
        reveal.last_attempt = Some(RevealAttempt { rect, visible, settles_at });
        ctx.request_repaint();
    }
}

/// The text of a panel error in `lang`. The family collection's drawing label at the end of a
/// detail line, such as "(Bold drawing)", is translated when the catalog has it. The rest of a
/// detail line quotes the user's input and is shown as is.
fn error_text(lang: crate::i18n::Lang, error: &str) -> String {
    let tr = |text: &str| crate::i18n::tr(lang, text).to_owned();
    let Some((key, detail)) = error.split_once('\n') else { return tr(error) };
    match STYLES.iter().map(|&style| face_detail(style)).find(|label| detail.ends_with(label.as_str())) {
        Some(label) => format!("{} {}{}", tr(key), &detail[..detail.len() - label.len()], tr(&label)),
        None => format!("{} {detail}", tr(key)),
    }
}

// The document and sequence stay fixed while the kerning and coverage sections draw.
// Keep their shared mapping lazy so collapsed sections do no mapping work.
type FrameGlyphMapping = std::cell::OnceCell<Result<Vec<(char, usize)>, String>>;

fn coverage_ui(
    ui: &mut egui::Ui,
    studio: &mut Studio,
    doc: &vectorcraft_doc::Document,
    mapping: &FrameGlyphMapping,
    ui_language: crate::i18n::Lang,
) -> (Option<usize>, Option<char>) {
    let tr = |message: &'static str| crate::i18n::tr(ui_language, message);
    let mut jump = None;
    let mut add = None;
    section(ui, tr("Glyph coverage"), |ui| {
        let label = ui.label(tr("Characters to check"));
        let coverage_input = ui.text_edit_singleline(&mut studio.coverage).labelled_by(label.id);
        if coverage_input.changed() {
            studio.character_set = 0;
            studio.missing_page = 0;
        }
        character_sets_ui(ui, studio, ui_language, coverage_input.id);
        let glyphs = match mapping.get_or_init(|| glyph_artboards(doc, &studio.sequence)) {
            Ok(glyphs) => glyphs,
            Err(error) => {
                let (message, detail) = error.split_once('\n').unwrap_or((error, ""));
                ui.label(format!("{} {detail}", crate::i18n::tr(ui_language, message)));
                return;
            }
        };
        let required = if studio.coverage.is_empty() { &studio.sample } else { &studio.coverage };
        let coverage = glyph_coverage(glyphs, required);
        let missing = coverage.missing;
        if !required.is_empty() {
            let message =
                format!("{} {}. {} {}.", tr("Missing glyph artboards"), missing.len(), tr("Unsupported characters"), coverage.unsupported.len());
            Notice::new(Tone::Neutral, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            if !coverage.unsupported.is_empty() {
                ui.label(coverage.unsupported.into_iter().take(32).map(|ch| format!("U+{:04X}", u32::from(ch))).collect::<Vec<_>>().join(" "));
            }
        }
        if !missing.is_empty() {
            let by_name = studio.sequence.is_empty() && require_saved_artboard_name_mapping(doc).is_ok();
            let at_capacity = glyphs.len() >= MAX_MAPPED_GLYPHS;
            let unavailable = if !by_name {
                Some(ARTBOARD_NAME_MAPPING_GUIDANCE)
            } else if at_capacity {
                Some("The font already has the maximum number of mapped glyphs.")
            } else {
                None
            };
            if let Some(reason) = unavailable {
                Notice::new(Tone::Neutral, tr(reason)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            let mut too_many = missing.len() > MAX_ADDED_GLYPH_ARTBOARDS;
            if too_many {
                ui.label(tr("Check at most 1,000 missing characters to add them all at once."));
            } else if unavailable.is_none() && glyphs.len() + missing.len() > MAX_MAPPED_GLYPHS {
                too_many = true;
                ui.label(tr("Adding all missing characters would map more than 65,000 glyphs."));
            }
            if Button::new(tr("Add all missing artboards")).enabled(unavailable.is_none() && !too_many).show(ui).clicked() {
                studio.add_all_missing = true;
                // The button goes away once nothing is missing.
                coverage_input.request_focus();
            }
            ui.push_id("missing-glyphs", |ui| {
                let page = glyph_page(ui, missing.len(), &mut studio.missing_page, ui_language);
                ui.horizontal_wrapped(|ui| {
                    for &ch in &missing[page] {
                        if glyph_button(ui, ch, tr("Add glyph artboard"), unavailable.is_none()).clicked() {
                            add = Some(ch);
                            coverage_input.request_focus();
                        }
                    }
                });
            });
        }
        let matching = filtered_glyphs_ui(ui, studio, glyphs, ui_language);
        ui.push_id("font-glyphs", |ui| {
            let page = glyph_page(ui, matching.len(), &mut studio.coverage_page, ui_language);
            ui.horizontal_wrapped(|ui| {
                for &(ch, index) in &matching[page] {
                    if glyph_button(ui, ch, tr("Go to glyph artboard"), true).clicked() {
                        jump = Some(index);
                    }
                }
            });
        });
        show_set_coverage(ui, glyphs, &studio.character_sets, ui_language);
    });
    (jump, add)
}

fn filtered_glyphs_ui(ui: &mut egui::Ui, studio: &mut Studio, glyphs: &[(char, usize)], ui_language: crate::i18n::Lang) -> Vec<(char, usize)> {
    let tr = |message: &'static str| crate::i18n::tr(ui_language, message);
    let label = ui.label(tr("Find a glyph by character or code point"));
    if ui.text_edit_singleline(&mut studio.coverage_filter).labelled_by(label.id).changed() {
        studio.coverage_page = 0;
    }
    let entries = [
        (GlyphFilter::All, "All glyph artboards"),
        (GlyphFilter::EmptyOutline, "Empty outlines"),
        (GlyphFilter::AuditFindings, "Outline audit findings"),
        (GlyphFilter::ComponentSources, "Component sources"),
        (GlyphFilter::ComposedGlyphs, "Composed glyphs"),
        (GlyphFilter::CustomMetrics, "Custom metrics"),
        (GlyphFilter::AttachedMarks, "Attached marks"),
        (GlyphFilter::WeightMasters, "Weight master families"),
        (GlyphFilter::WeightMasterFindings, "Weight master families with findings"),
        (GlyphFilter::WeightMastersClear, "Weight master families without findings"),
    ]
    .map(|(filter, label)| Entry::new(filter, tr(label)));
    let filters = Select::new(tr("Filter glyph artboards"), Bind::given(studio.glyph_filter), &entries);
    if let Some(&picked) = fitted_select(ui, filters).show(ui).events.committed()
        && picked != studio.glyph_filter
    {
        studio.glyph_filter = picked;
        studio.coverage_page = 0;
    }
    let audit = studio.audit.as_ref().map(|(_, audit)| audit);
    let characters = match studio.glyph_filter.characters(glyphs, &studio.features, audit) {
        Ok(characters) => characters,
        Err(error) => {
            let (message, detail) = error.split_once('\n').unwrap_or((&error, ""));
            let message = format!("{} {detail}", crate::i18n::tr(ui_language, message));
            Notice::new(Tone::Neutral, message.trim().to_owned()).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            return Vec::new();
        }
    };
    let filter = studio.coverage_filter.trim();
    let matching: Vec<_> = glyphs
        .iter()
        .copied()
        .filter(|&(ch, _)| matches_glyph(ch, filter) && characters.as_ref().is_none_or(|characters| characters.contains(&ch)))
        .collect();
    if matching.is_empty() {
        Notice::new(Tone::Neutral, tr("No matching glyph artboards.")).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    matching
}

/// The characters of entry `index` of the character set picker: 0 is the typed characters, then the
/// built-in sets, then the custom sets by name.
fn character_set_characters(studio: &Studio, index: usize) -> Option<String> {
    let custom = index.checked_sub(CHARACTER_SETS.len() + 1)?;
    studio.character_sets.values().nth(custom).cloned()
}

/// Selects entry `picked` of the character set picker and checks its characters.
fn pick_character_set(studio: &mut Studio, picked: usize) {
    let characters = match picked.checked_sub(1).and_then(|index| CHARACTER_SETS.get(index)) {
        Some(&(name, _)) => builtin_character_set(name),
        None => character_set_characters(studio, picked),
    };
    studio.character_set = picked;
    studio.character_set_notice = None;
    studio.character_set_announce = false;
    studio.character_set_name =
        picked.checked_sub(CHARACTER_SETS.len() + 1).and_then(|index| studio.character_sets.keys().nth(index)).cloned().unwrap_or_default();
    if let Some(characters) = characters {
        studio.coverage = characters;
        studio.missing_page = 0;
    }
}

/// Saves the checked characters as the custom set named in the name field and selects it.
fn save_character_set(studio: &mut Studio) {
    let name = studio.character_set_name.trim().to_owned();
    let replaced = studio.character_sets.insert(name.clone(), studio.coverage.clone()).is_some();
    let position = studio.character_sets.keys().position(|key| *key == name).unwrap_or_default();
    studio.character_set = CHARACTER_SETS.len() + 1 + position;
    let message = if replaced { "Character set replaced." } else { "Character set saved." };
    studio.character_set_notice = Some((message, studio.coverage.clone()));
    studio.character_set_announce = true;
}

/// Removes the selected custom set and selects the typed characters.
fn remove_character_set(studio: &mut Studio) {
    if let Some(key) = studio.character_set.checked_sub(CHARACTER_SETS.len() + 1).and_then(|index| studio.character_sets.keys().nth(index)).cloned() {
        studio.character_sets.remove(&key);
        studio.character_set_notice = Some(("Character set removed.", studio.coverage.clone()));
        studio.character_set_announce = true;
    }
    studio.character_set = 0;
}

fn character_sets_ui(ui: &mut egui::Ui, studio: &mut Studio, lang: crate::i18n::Lang, characters_field: egui::Id) {
    let tr = |message: &'static str| crate::i18n::tr(lang, message);
    let mut entries = vec![Entry::new(0, tr("Typed characters").to_owned())];
    entries.extend(CHARACTER_SETS.iter().enumerate().map(|(index, &(name, _))| Entry::new(index + 1, tr(name).to_owned())));
    // Custom entries are marked so a custom name never reads as Typed characters or a built-in set.
    let custom_label = tr("{name} (custom)");
    entries.extend(
        studio
            .character_sets
            .keys()
            .enumerate()
            .map(|(index, name)| Entry::new(CHARACTER_SETS.len() + 1 + index, custom_label.replace("{name}", name))),
    );
    if studio.character_set >= entries.len() {
        studio.character_set = 0;
    }
    let sets = Select::new(tr("Character set"), Bind::given(studio.character_set), &entries);
    if let Some(&picked) = fitted_select(ui, sets).show(ui).events.committed() {
        pick_character_set(studio, picked);
    }
    let label = tr("Character set name");
    ui.label(label);
    TextField::new(label, Bind::bound(&mut studio.character_set_name)).show(ui);
    let name = studio.character_set_name.trim();
    let exists = studio.character_sets.contains_key(name);
    let checked = validate_character_set(name, &studio.coverage);
    if let (Err(error), false) = (&checked, name.is_empty()) {
        let (message, detail) = error.split_once('\n').unwrap_or((error.as_str(), ""));
        ui.label(format!("{} {detail}", crate::i18n::tr(lang, message)));
    }
    let valid = (exists || studio.character_sets.len() < MAX_CUSTOM_CHARACTER_SETS) && checked.is_ok();
    let custom = studio.character_set > CHARACTER_SETS.len();
    ui.horizontal_wrapped(|ui| {
        let save = if exists { tr("Replace character set") } else { tr("Save as character set") };
        if Button::new(save).enabled(valid).show(ui).clicked() {
            save_character_set(studio);
        }
        if Button::new(tr("Remove character set")).enabled(custom).show(ui).clicked() {
            remove_character_set(studio);
            // The button is disabled once Typed characters is selected.
            ui.memory_mut(|memory| memory.request_focus(characters_field));
        }
    });
    if studio.character_set_notice.as_ref().is_some_and(|(_, characters)| *characters != studio.coverage) {
        studio.character_set_notice = None;
        studio.character_set_announce = false;
    }
    if let Some((message, _)) = &studio.character_set_notice {
        // The notice is not a live region: a live region speaks only when its text changes, so a second save
        // with the same message would be silent. Each change is announced once instead, by the pass that shows it.
        if studio.character_set_announce && !craft::ui::runtime::measure::active(ui.ctx()) {
            studio.character_set_announce = false;
            announce(ui.ctx(), tr(message), Politeness::Polite);
        }
        Notice::new(Tone::Good, tr(message)).layout(NoticeLayout::Inline).show(ui);
    }
    let saved = studio.saved.as_ref().and_then(|settings| settings.get("characterSets")).cloned().unwrap_or_else(|| serde_json::json!({}));
    if serde_json::to_value(&studio.character_sets).ok().as_ref() != Some(&saved) {
        ui.label(tr("Click Save Settings to keep custom character sets with the document."));
    }
}

fn show_set_coverage(ui: &mut egui::Ui, glyphs: &[(char, usize)], custom: &std::collections::BTreeMap<String, String>, lang: crate::i18n::Lang) {
    section(ui, crate::i18n::tr(lang, "Character set coverage"), |ui| {
        for row in character_set_coverage(glyphs, custom) {
            let name = if row.custom { row.name.as_str() } else { crate::i18n::tr(lang, &row.name) };
            let mapped = crate::i18n::tr(lang, "{mapped} of {total} mapped, {missing} missing")
                .replace("{mapped}", &row.mapped.to_string())
                .replace("{total}", &row.total.to_string())
                .replace("{missing}", &row.missing.to_string());
            ui.label(format!("{name}: {mapped}"));
        }
    });
}

fn glyph_page(ui: &mut egui::Ui, count: usize, page: &mut usize, lang: crate::i18n::Lang) -> std::ops::Range<usize> {
    const PAGE_SIZE: usize = 32;
    let pages = count.div_ceil(PAGE_SIZE).max(1);
    *page = (*page).min(pages - 1);
    if pages > 1 {
        // The notice takes the width it is offered, so it stands above the row instead of widening it.
        let status = format!("{} {} / {pages}", crate::i18n::tr(lang, "Page"), *page + 1);
        Notice::new(Tone::Neutral, status).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(*page > 0, egui::Button::new(crate::i18n::tr(lang, "Previous page"))).clicked() {
                *page -= 1;
            }
            if ui.add_enabled(*page + 1 < pages, egui::Button::new(crate::i18n::tr(lang, "Next page"))).clicked() {
                *page += 1;
            }
        });
    }
    let start = *page * PAGE_SIZE;
    start..(start + PAGE_SIZE).min(count)
}

fn glyph_label(ch: char) -> String {
    format!("{ch}  U+{:04X}", u32::from(ch))
}

fn glyph_button(ui: &mut egui::Ui, ch: char, action: &str, enabled: bool) -> egui::Response {
    let label = glyph_label(ch);
    let id = ui.make_persistent_id(ch);
    // Allocate directly in the wrapping row so the whole button moves to the next line.
    let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
        let style: egui::widget_style::ButtonStyle = ui.widget_style(id, &Default::default());
        let button = egui::WidgetAtom::new(&label).id(id).sense(egui::Sense::click());
        let response = style.atom_layout.apply(button).show(ui).response;
        if let Some(cursor) = ui.visuals().interact_cursor
            && response.hovered()
        {
            ui.ctx().set_cursor_icon(cursor);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
        response
    });
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(format!("{label} {action}")));
    response.on_hover_text(action)
}

fn matches_glyph(ch: char, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let mut query = filter.chars();
    if let (Some(query), None) = (query.next(), query.next()) {
        return query == ch;
    }
    let upper = filter.to_ascii_uppercase();
    if let Some(value) = upper.strip_prefix("U+").and_then(|code| u32::from_str_radix(code, 16).ok()).and_then(char::from_u32) {
        return ch == value;
    }
    let code = upper.strip_prefix("U+").unwrap_or(&upper);
    !code.is_empty() && format!("{:04X}", u32::from(ch)).starts_with(code)
}

fn kerning_ui(ui: &mut egui::Ui, studio: &mut Studio, doc: &vectorcraft_doc::Document, mapping: &FrameGlyphMapping, lang: crate::i18n::Lang) -> bool {
    let tr = |message: &'static str| crate::i18n::tr(lang, message);
    let mut changed = false;
    section(ui, tr("Edit kerning pairs"), |ui| {
        let Ok(mut pairs) = kerning_pairs(&studio.pairs) else {
            ui.label(tr("Correct the kerning rules before editing individual pairs."));
            return;
        };
        let mut choices: std::collections::BTreeSet<_> = pairs.iter().map(|&(left, right, _)| (left, right)).collect();
        if choices.len() != pairs.len() {
            ui.label(tr("Remove duplicate kerning rules before editing individual pairs."));
            return;
        }
        if pairs.len() < MAX_KERNING_PAIRS
            && let Ok(mapped) = mapping.get_or_init(|| glyph_artboards(doc, &studio.sequence))
        {
            let valid = |ch: char| !ch.is_whitespace() && !ch.is_control() && mapped.binary_search_by_key(&ch, |(key, _)| *key).is_ok();
            choices.extend(
                studio
                    .sample
                    .lines()
                    .take(20)
                    .flat_map(|line| line.chars().take(79).zip(line.chars().skip(1)).filter(move |&(a, b)| valid(a) && valid(b))),
            );
        }
        if choices.is_empty() {
            ui.label(tr("Enter sample text to choose a pair."));
            return;
        }
        if !studio.pair.is_some_and(|pair| choices.contains(&pair)) {
            studio.pair = choices.first().copied();
        }
        let entries: Vec<_> = choices.into_iter().map(|(a, b)| Entry::new(Some((a, b)), format!("{a}{b}"))).collect();
        if let Some(picked) = Select::new(tr("Kerning pair"), Bind::given(studio.pair), &entries).show(ui).events.committed().copied() {
            studio.pair = picked;
        }
        let Some((left, right)) = studio.pair else { return };
        let index = pairs.iter().position(|&(a, b, _)| a == left && b == right);
        let mut delta = index.map_or(0, |i| pairs[i].2);
        let label = ui.label(tr("Kerning adjustment in font units"));
        if ui.add(egui::DragValue::new(&mut delta)).labelled_by(label.id).changed() {
            if let Some(index) = index {
                pairs[index].2 = delta;
            } else {
                pairs.push((left, right, delta));
            }
            studio.pairs = pairs.iter().map(|(a, b, value)| format!("{a}{b} {value}")).collect::<Vec<_>>().join(", ");
            changed = true;
        }
    });
    changed
}

/// Shows Create Font as a modeless dialog layer of the window, so the pointer and the wheel over it stay in it.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if !app.ui.font_drafts.is_empty() {
        app.ui.font_drafts.retain(|uid, _| app.session.documents().iter().any(|doc| doc.uid == *uid));
    }
    if !app.ui.font_export_warnings.is_empty() {
        app.ui.font_export_warnings.retain(|uid, _| app.session.documents().iter().any(|doc| doc.uid == *uid));
    }
    if !app.ui.font_studio.as_ref().is_some_and(|s| s.open) {
        app.ui.font_import_pick = None;
        app.ui.font_import_collection = None;
        app.ui.font_import_coverage = None;
        return;
    }
    let Some(mut s) = app.ui.font_studio.take() else { return };
    let st = app.session.active();
    let uid = st.map(|st| st.uid);
    if s.uid != uid {
        if let Some(uid) = s.uid
            && app.session.documents().iter().any(|doc| doc.uid == uid)
        {
            s.preview = None;
            s.spacing = None;
            app.ui.font_drafts.insert(uid, s);
        }
        s = uid.and_then(|uid| app.ui.font_drafts.remove(&uid)).unwrap_or_default();
    }
    let saved = st.and_then(|st| st.doc.unknown.get(KEY));
    if s.uid != uid || saved != s.saved.as_ref() {
        let before = s.saved.as_ref().and_then(serde_json::Value::as_object);
        let after = saved.and_then(serde_json::Value::as_object);
        let unaffected = |(key, _): &(&String, &serde_json::Value)| !matches!(key.as_str(), "sequence" | "autoSpace");
        let only_assignment_settings =
            s.uid == uid && before.zip(after).is_some_and(|(before, after)| before.iter().filter(unaffected).eq(after.iter().filter(unaffected)));
        if only_assignment_settings {
            let previous = before.and_then(|settings| settings.get("sequence")).and_then(serde_json::Value::as_str).unwrap_or("");
            if s.sequence == previous {
                s.sequence = after.and_then(|settings| settings.get("sequence")).and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
            }
            let fitted_spacing = |settings: Option<&serde_json::Map<String, serde_json::Value>>| {
                settings.and_then(|settings| settings.get("autoSpace")).and_then(serde_json::Value::as_bool).unwrap_or(false)
            };
            if s.auto_space == fitted_spacing(before) {
                s.auto_space = fitted_spacing(after);
            }
            s.suggestion = None;
            s.assign_use_names = false;
        } else {
            s = saved.cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_else(|| Studio { margin: 50, ..Default::default() });
        }
        s.uid = uid;
        s.saved = saved.cloned();
    }
    if let Some(st) = st
        && s.revision != st.revision
    {
        s.revision = st.revision;
        s.preview = None;
        s.spacing = None;
        s.mapped.clear();
        s.checked_format = None;
        if s.audit.as_ref().is_some_and(|(revision, _)| *revision != st.revision) {
            s.audit = None;
        }
        s.master_view.invalidate(st.revision);
        s.clear_specimen_notice();
    }
    let lang = app.ui_language();
    let tr = |v: &'static str| crate::i18n::tr(lang, v);
    let mut open = true;
    let mut action = None;
    let mut collection_action = None;
    let mut coverage_action = None;
    let mut jump = None;
    let mut add = None;
    let mut assign = false;
    let picked = st.map(|st| crate::panels::artboards::tool_selection(app, st.doc.artboards.len())).unwrap_or_default();
    let active_board = st.and_then(|st| app.view().and_then(|view| st.doc.artboards.get(view.artboard)));
    if active_board.map(|board| board.id) != s.opened_glyph {
        s.opened_glyph = None;
    }
    // A tool window: Tab and Shift+Tab move on past its first and last controls to the rest of the window.
    let width = s.min_dialog_width;
    let least_width = width.max(LEAST_DIALOG_WIDTH);
    let fit_rect = s.fit_dialog_rect;
    let dialog = Dialog::new(tr("Create Font").to_owned())
        .modeless()
        .resizable(true)
        .initial_focus(Initial::Keep)
        .overlay(|overlay| {
            let focus = overlay.focus.trap(false);
            overlay.focus(focus).min_size(egui::vec2(least_width, 0.)).fit_saved_layer_size_to_room(true)
        })
        .opened(Bind::bound(&mut open));
    // A section opened or closed after the dialog opened resizes the dialog to the body from the same top left, or from
    // where the user moved it, until the user resizes it.
    let dialog = match fit_rect {
        Some(rect) => dialog.first_place(rect.min, egui::Align2::LEFT_TOP).overlay(|overlay| overlay.size(rect.size())),
        None => dialog,
    };
    let mut body = |ui: &mut egui::Ui| {
        ui.push_id(uid, |ui| {
            if st.is_some() {
                ui.label(tr("Use closed paths on one artboard per glyph. The artboard width sets the default advance."));
                ui.label(tr("Name each artboard A, B, U+0043, etc. or enter the characters in order."));
            }
            section_header(ui, tr("Import font outlines")).default_open(st.is_none()).show(ui, |ui| {
                let label = tr("Characters to import");
                ui.label(label);
                let choosing = app.ui.font_import_collection.is_some() || app.ui.font_import_coverage.is_some();
                TextField::new(label, Bind::bound(&mut s.import_characters)).enabled(!choosing).show(ui);
                if Button::new(tr("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC")).enabled(!choosing).show(ui).clicked() {
                    action = Some("import");
                }
                if Button::new(tr("Browse font characters")).enabled(!choosing).show(ui).clicked() {
                    action = Some("browse");
                }
            });
            if let Some(pending) = app.ui.font_import_collection.as_mut() {
                collection_action = choose_collection_face(ui, pending, lang);
            }
            if let Some(pending) = app.ui.font_import_coverage.as_mut() {
                coverage_action = choose_font_characters(ui, pending, lang);
            }
            let scroll_to_error = std::mem::take(&mut app.ui.scroll_to_font_import_error);
            if let Some(error) = &app.ui.font_import_error {
                let response = show_error_text(ui, panel_error_text(lang, app.ui.font_import_error_export, error));
                if scroll_to_error {
                    response.scroll_to_me(None);
                }
            }
            let Some(st) = st else { return };
            let mut changed = false;
            section(ui, tr("Font metadata"), |ui| {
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
                    let label = tr(caption);
                    ui.label(label);
                    let before = value.clone();
                    TextField::new(label, Bind::bound(&mut *value)).limit(None).escape_keeps().show(ui);
                    changed |= *value != before;
                }
                for (caption, value) in
                    [("Copyright", &mut metadata.copyright), ("Description", &mut metadata.description), ("License text", &mut metadata.license)]
                {
                    let label = tr(caption);
                    ui.label(label);
                    let before = value.clone();
                    TextField::new(label, Bind::bound(&mut *value)).lines(2).tab_inserts(false).escape_keeps().show(ui);
                    changed |= *value != before;
                }
            });
            section(ui, tr("Glyph components and anchors"), |ui| {
                for (caption, value) in [
                    ("Components (Á=A+´@300:720)", &mut s.features.components),
                    ("Base anchors (A=top:300:700)", &mut s.features.base_anchors),
                    ("Mark anchors (choose top or bottom)", &mut s.features.mark_anchors),
                ] {
                    let label = tr(caption);
                    ui.label(label);
                    let before = value.clone();
                    TextField::new(label, Bind::bound(&mut *value)).lines(2).tab_inserts(false).escape_keeps().show(ui);
                    changed |= *value != before;
                }
                ui.label(tr("Use @anchor to align a mark to the first component's matching base anchor."));
                ui.label(tr("Composed glyphs use the first component's advance and metrics."));
            });
            for (caption, field) in [("Family", &mut s.family), ("Characters", &mut s.sequence), ("Kerning (AV -60, To -30)", &mut s.pairs)] {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(tr(caption));
                    changed |= ui.text_edit_singleline(field).labelled_by(label.id).changed();
                });
            }
            section(ui, tr("Assign glyph artboards"), |ui| {
                ui.label(tr("Select artboards with the Artboard tool. Enter one character per artboard in document order."));
                let label = tr("Characters to assign");
                ui.label(label);
                TextField::new(label, Bind::bound(&mut s.assign_characters)).show(ui);
                let saved_sequence = saved.and_then(|settings| settings.get("sequence")).and_then(serde_json::Value::as_str).unwrap_or("");
                if !saved_sequence.is_empty() {
                    Checkbox::new(Bind::bound(&mut s.assign_use_names)).label(tr("Convert the saved character sequence to artboard names")).show(ui);
                }
                let draft_sequence = !s.sequence.is_empty() && s.sequence != saved_sequence;
                if draft_sequence {
                    ui.label(tr("Clear or save the character sequence before assigning glyphs."));
                }
                let saved_fitted = saved.map(|settings| settings.get("autoSpace").and_then(serde_json::Value::as_bool).unwrap_or(false));
                if saved_fitted.is_some_and(|fitted| fitted != s.auto_space) {
                    let note = if s.auto_space {
                        tr("Changing the glyph mapping saves fitted spacing with the saved margin.")
                    } else {
                        tr("Changing the glyph mapping saves fixed spacing.")
                    };
                    Notice::new(Tone::Neutral, note).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
                }
                let saved_number =
                    |key: &str, default: u64| saved.and_then(|settings| settings.get(key)).and_then(serde_json::Value::as_u64).unwrap_or(default);
                let draft_metrics =
                    saved_number("margin", 50) != u64::from(s.margin) || saved_number("baseline", 800) != u64::from(s.baseline.unwrap_or(800));
                if s.auto_space && draft_metrics {
                    let note = if saved.is_some() {
                        tr("Assigning checks fitted advances with the saved margin and baseline. Save Settings to check with the values shown.")
                    } else {
                        tr("Assigning checks fitted advances with the default margin of 50 and baseline of 800 until settings are saved.")
                    };
                    Notice::new(Tone::Neutral, note).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
                }
                let matches = !picked.is_empty() && picked.len() == s.assign_characters.chars().count();
                let names_active = !draft_sequence && (saved_sequence.is_empty() || s.assign_use_names);
                assign = Button::new(tr("Assign characters")).enabled(names_active && matches).show(ui).clicked();
                if let Some((revision, count, unchecked)) = &s.assigned_artboards
                    && *revision == st.revision
                {
                    let mut message = format!("{} {count}", tr("Glyph artboards renamed"));
                    let mut tone = Tone::Good;
                    if !unchecked.is_empty() {
                        message = format!("{message}\n{} {unchecked}", tr("Check the fitted advances for unfinished glyphs after drawing."));
                        tone = Tone::Neutral;
                    }
                    // As with the character set notice, each assignment is announced once by the pass that shows it.
                    if s.assigned_announce && !craft::ui::runtime::measure::active(ui.ctx()) {
                        s.assigned_announce = false;
                        announce(ui.ctx(), message.clone(), Politeness::Polite);
                    }
                    Notice::new(tone, message).layout(NoticeLayout::Inline).show(ui);
                }
            });
            let sample_label = ui.label(tr("Sample"));
            changed |= ui.add(egui::TextEdit::multiline(&mut s.sample).desired_rows(2)).labelled_by(sample_label.id).changed();
            changed |= captioned_slider(ui, s.baseline.get_or_insert(800), 0..=1000, tr("Baseline from top (1,000 units)"));
            section(ui, tr("Font metrics"), |ui| {
                let baseline = s.baseline.unwrap_or(800) as i16;
                let metrics = &mut s.features.font_metrics;
                for (caption, field, initial, range) in [
                    ("Ascender", &mut metrics.ascent, baseline, 0..=16000),
                    ("Descender", &mut metrics.descent, baseline - 1000, -16000..=0),
                    ("Cap height", &mut metrics.cap_height, 700, 1..=16000),
                    ("X-height", &mut metrics.x_height, 500, 1..=16000),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        let mut enabled = field.is_some();
                        let toggle = ui.checkbox(&mut enabled, tr(caption));
                        if toggle.changed() {
                            *field = enabled.then_some(initial.clamp(*range.start(), *range.end()));
                            changed = true;
                        }
                        if let Some(value) = field {
                            changed |= ui.add(egui::DragValue::new(value).range(range)).labelled_by(toggle.id).changed();
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(tr("Line gap"));
                    changed |= ui.add(egui::DragValue::new(&mut metrics.line_gap).range(0..=16000)).labelled_by(label.id).changed();
                });
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(tr("Space advance"));
                    changed |= ui.add(egui::DragValue::new(&mut metrics.space_advance).range(0..=16000)).labelled_by(label.id).changed();
                });
                let line_height = i32::from(metrics.ascent.unwrap_or(baseline)) - i32::from(metrics.descent.unwrap_or(baseline - 1000))
                    + i32::from(metrics.line_gap);
                Notice::new(Tone::Neutral, format!("{} {line_height}", tr("Line height in font units")))
                    .layout(NoticeLayout::Inline)
                    .announce(Politeness::Polite)
                    .show(ui);
            });
            section(ui, tr("Family style"), |ui| {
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
                    } else {
                        s.features.slant_axis = false;
                    }
                    changed = true;
                }
                if matches!(style, Style::Italic | Style::BoldItalic) {
                    ui.horizontal_wrapped(|ui| {
                        let label = ui.label(tr("Italic angle in degrees"));
                        changed |= ui.add(egui::DragValue::new(&mut s.features.italic_angle).range(-45..=45)).labelled_by(label.id).changed();
                    });
                }
                if !s.features.weight_masters.is_empty() || !s.features.intermediate_masters.is_empty() {
                    ui.label(tr("Named weight instances"));
                    let weight = s.instance_weight.get_or_insert(700);
                    ui.horizontal_wrapped(|ui| {
                        let weight_label = ui.label(tr("Weight"));
                        ui.add(egui::DragValue::new(weight).range(401..=900)).labelled_by(weight_label.id);
                        let name_label = ui.label(tr("Style name"));
                        // An id scope here would limit the field to the rest of the row, so the field carries its own id.
                        let name = egui::TextEdit::singleline(&mut s.instance_name).id_salt((s.uid, "instance-name"));
                        ui.add(name).labelled_by(name_label.id);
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
                    ui.horizontal_wrapped(|ui| {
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
                    ui.horizontal_wrapped(|ui| {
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
                    changed |= captioned_slider(ui, &mut s.features.preview_width, 75..=100, tr("Preview width (%)"));
                }
                let upright = matches!(s.features.style, Style::Regular | Style::Bold);
                changed |=
                    ui.add_enabled(upright || s.features.slant_axis, egui::Checkbox::new(&mut s.features.slant_axis, tr("Slant axis"))).changed();
                if !upright {
                    ui.label(tr("The slant axis requires upright base outlines."));
                }
                if s.features.slant_axis {
                    changed |= captioned_slider(ui, &mut s.features.preview_slant, -12..=0, tr("Preview slant (degrees)"));
                }
            });
            changed |= ui.checkbox(&mut s.auto_space, tr("Fit margins to visible outlines")).changed();
            if s.auto_space {
                changed |= captioned_slider(ui, &mut s.margin, 0..=500, tr("Margin on each side"));
                if !s.features.glyph_metrics.is_empty() {
                    ui.label(tr("Custom glyph metrics override margin fitting. Reset a glyph's metrics to use the fitted margins."));
                }
            }
            ui.horizontal_wrapped(|ui| {
                slider_in_row(ui, s.gap.get_or_insert(50), 0..=500, tr("Target gap"));
                if ui.button(tr("Suggest Kerning")).clicked() {
                    action = Some("kern");
                }
            });
            ui.label(tr("Suggestions use the first 80 characters before substitutions and keep existing pairs."));
            section(ui, tr("Glyph metrics"), |ui| {
                let label = tr("Character for custom metrics");
                ui.label(label);
                let character = TextField::new(label, Bind::bound(&mut s.metric_character)).limit(None).escape_keeps().show(ui).response.id;
                if ui.button(tr("Set custom metrics")).clicked() {
                    match s.set_custom_metrics(&st.doc) {
                        Ok(()) => changed = true,
                        Err(error) => s.error = error,
                    }
                }
                let mut remove = None;
                egui::ScrollArea::vertical().id_salt("imported-glyph-metrics").max_height(170.).show(ui, |ui| {
                    for (ch, metrics) in &mut s.features.glyph_metrics {
                        ui.push_id(*ch, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(ch.to_string());
                                let advance = ui.label(format!("{} {ch}", tr("Advance")));
                                let advance = ui.add(egui::DragValue::new(&mut metrics.advance).range(0..=16000)).labelled_by(advance.id);
                                if advance.gained_focus() {
                                    advance.scroll_to_me(None);
                                }
                                changed |= advance.changed();

                                let bearing = ui.label(format!("{} {ch}", tr("Left bearing")));
                                let bearing = ui.add(egui::DragValue::new(&mut metrics.left_bearing).range(-16000..=16000)).labelled_by(bearing.id);
                                if bearing.gained_focus() {
                                    bearing.scroll_to_me(None);
                                }
                                changed |= bearing.changed();

                                let reset = ui.button(format!("{} {ch}", tr("Reset metrics")));
                                if reset.gained_focus() {
                                    reset.scroll_to_me(None);
                                }
                                if reset.clicked() {
                                    remove = Some((*ch, reset.has_focus()));
                                }
                            });
                        });
                    }
                });
                if let Some((ch, had_focus)) = remove {
                    s.features.glyph_metric_links.remove(&ch);
                    s.features.glyph_metrics.remove(&ch);
                    if had_focus {
                        focus::request(ui.ctx(), FocusTarget::Id(character));
                    }
                    changed = true;
                }
            });
            changed |= linked_metrics_ui(ui, &mut s, &mut action, lang);
            let mapping = FrameGlyphMapping::new();
            changed |= kerning_ui(ui, &mut s, &st.doc, &mapping, lang);
            section(ui, tr("Apply kerning to groups"), |ui| {
                let left = ui.label(tr("Left characters"));
                ui.text_edit_singleline(&mut s.kern_left).labelled_by(left.id);
                let right = ui.label(tr("Right characters"));
                ui.text_edit_singleline(&mut s.kern_right).labelled_by(right.id);
                let amount = ui.label(tr("Kerning adjustment in font units"));
                ui.add(egui::DragValue::new(&mut s.kern_delta)).labelled_by(amount.id);
                if ui.button(tr("Set all combinations")).clicked() {
                    action = Some("kern-group");
                }
            });
            if changed {
                s.audit = None;
                s.master_view.clear();
            }
            (jump, add) = coverage_ui(ui, &mut s, &st.doc, &mapping, lang);
            section(ui, tr("OpenType features"), |ui| {
                ui.label(tr("Map each source and replacement to an artboard. Separate rules with commas."));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr("Import Feature File…")).clicked() {
                        action = Some("fea-import");
                    }
                    if ui.button(tr("Export Feature File…")).clicked() {
                        action = Some("fea-export");
                    }
                });
                let f = &mut s.features;
                for (title, field) in [
                    ("Ligatures (fi=ﬁ)", &mut f.ligatures),
                    ("Ligature carets in font units (ﬃ=200+400)", &mut f.ligature_carets),
                    ("Alternates (A=BC)", &mut f.alternates),
                    ("Color layers (A=B#FF0000+C#0066FF)", &mut f.layers),
                    ("Weight masters (A=B)", &mut f.weight_masters),
                ] {
                    let label = if title == "Color layers (A=B#FF0000+C#0066FF)" {
                        ui.label(format!("{} · C@gradient", tr(title)))
                    } else {
                        ui.label(tr(title))
                    };
                    changed |= ui.text_edit_singleline(field).labelled_by(label.id).changed();
                }
                if !f.alternates.is_empty() {
                    changed |= captioned_slider(ui, &mut f.preview_alternate, 0..=32, tr("Preview alternate (0 for original)"));
                }
                if !f.weight_masters.is_empty() {
                    ui.label(tr("Match the regular and heavy outlines point for point. Export variable fonts as TTF, OTF, WOFF or WOFF2."));
                    changed |= captioned_slider(ui, &mut f.preview_weight, 400..=900, tr("Preview weight"));
                }
                section(ui, tr("Small caps, fractions and contextual alternates"), |ui| {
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
                changed |= edit_palettes(ui, &mut s, &st.doc, lang);
                changed |= variation_sequences_ui(ui, &mut s, &st.doc, lang);
            });
            if changed {
                s.suggestion = None;
                s.preview = None;
                s.spacing = None;
                s.error.clear();
                s.mapped.clear();
                s.checked_format = None;
                s.audit = None;
                s.master_view.clear();
                s.clear_specimen_notice();
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Save Settings")).clicked() {
                    action = Some("settings");
                }
                if ui.button(tr("Preview")).clicked() {
                    action = Some("");
                }
                if ui.button(tr("Spacing proof")).clicked() {
                    action = Some("spacing");
                }
                if ui.button(tr("Validate TTF")).clicked() {
                    action = Some("validate");
                }
                if Button::new(tr("Check Outlines")).show(ui).clicked() {
                    action = Some("audit");
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Export"));
                for ext in ["ttf", "otf", "woff", "woff2", "svg", "ufoz"] {
                    if ui.button(ext.to_ascii_uppercase()).clicked() {
                        action = Some(ext);
                    }
                }
                if ui.button(tr("PNG Proof")).clicked() {
                    action = Some("png");
                }
                if ui.button(tr("PDF Specimen")).clicked() {
                    action = Some("pdf");
                }
                if ui.button(tr("Web font package")).clicked() {
                    action = Some("web");
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Family collection"));
                for ext in ["ttc", "otc"] {
                    if ui.button(ext.to_ascii_uppercase()).clicked() {
                        action = Some(ext);
                    }
                }
            });
            if let Some(format) = s.checked_format {
                let message = format!("{format} {}", tr("export is ready."));
                Notice::new(Tone::Good, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            if let Some((_, audit)) = &s.audit {
                jump = jump.or(show_outline_audit(ui, audit, &mut s.audit_page, &mut s.audit_announce, lang));
            }
            if !s.features.weight_masters.trim().is_empty() || !s.features.intermediate_masters.is_empty() {
                let (inspect, master_jump) = s.master_view.show(ui, lang);
                if inspect {
                    action = Some("master-view");
                }
                jump = jump.or(master_jump);
            }
            if let Some(message) = s.specimen_sizes.as_deref().and_then(|sizes| specimen_size_notice(lang, sizes)) {
                Notice::new(Tone::Good, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            if !s.mapped.is_empty() {
                ui.label(&s.mapped);
            }
            if let Some(rows) = &s.preview {
                ui.label(tr("The preview shows up to 80 characters per line and clips text at the right edge."));
                let sample = if s.sample.is_empty() { &s.mapped } else { &s.sample };
                for (index, (image, line)) in rows.iter().zip(sample.split('\n')).enumerate() {
                    let id = egui::Id::unique(("font-proof", index));
                    let texture = ctx.load_texture_cached("font-proof", id, image.clone(), egui::TextureOptions::LINEAR);
                    let alt = format!("{} {}", tr("Font preview"), line.trim_end_matches('\r').chars().take(80).collect::<String>());
                    ui.add(egui::Image::new((texture.id(), egui::vec2(420., 90.))).alt_text(alt));
                }
            }
            if let Some(rows) = &s.spacing {
                Notice::new(Tone::Good, tr("Spacing proof ready.")).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
                show_spacing_table(ui, rows, lang);
                if ui.button(tr("Save spacing CSV")).clicked() {
                    action = Some("csv");
                }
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
            if let Some(board) = active_board.filter(|board| Some(board.id) == s.opened_glyph) {
                let message = format!("{} {}", tr("Active glyph artboard"), board.name);
                Notice::new(Tone::Good, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
        });
        if !s.error.is_empty() {
            show_error(ui, lang, &s.error);
        }
        if let Some(warnings) = uid.and_then(|uid| app.ui.font_export_warnings.get(&uid)) {
            let warnings: Vec<_> = warnings.iter().map(|warning| crate::i18n::tr(lang, warning)).collect();
            Notice::new(Tone::Warn, warnings.join(" ")).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
        reveal_focused(ui, &mut s.reveal);
    };
    // The body scrolls inside the dialog, so a control that takes the focus scrolls into view.
    let mut measured_width = width;
    let mut measured_rect = fit_rect;
    dialog.show(ui, |ui, _| {
        // The scroll view ends where the dialog shows its body, so a control scrolled into the view is in sight.
        let shown = (ui.clip_rect().bottom() - ui.max_rect().top()).max(0.);
        let body_width = ui.max_rect().width();
        let scroll = egui::ScrollArea::vertical().id_salt("create-font-body").max_height(shown).min_scrolled_height(shown.min(64.)).show(ui, |ui| {
            body(ui);
        });
        if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
            let scrollbar = if scroll.content_size.y > scroll.inner_rect.height() { ui.spacing().scroll.allocated_width() } else { 0. };
            let viewport_width = body_width - scrollbar;
            let content_width = scroll.content_size.x;
            let layer = ui.ctx().memory(|memory| memory.area_rect(ui.layer_id().id));
            // Keep the previous floor unless the content exceeds the offered width by more than a pixel.
            if content_width - viewport_width > 1. / ui.pixels_per_point()
                && let Some(layer) = layer
            {
                let chrome = (layer.width() - body_width).max(0.);
                measured_width = content_width + chrome + scrollbar;
            }
            // The height that shows the whole body: the layer's chrome around the scroll view and the body's height.
            if let Some(layer) = layer {
                let height = layer.height() - scroll.inner_rect.height() + scroll.content_size.y;
                let size = egui::vec2(layer.width(), height);
                if fit_rect.is_none_or(|fit| (fit.size() - size).abs().max_elem() > 0.5) {
                    measured_rect = Some(egui::Rect::from_min_size(fit_rect.map_or(layer.min, |fit| fit.min), size));
                }
            }
        }
    });
    if measured_width != width {
        s.min_dialog_width = measured_width;
        ctx.request_repaint();
    }
    if measured_rect != fit_rect {
        s.fit_dialog_rect = measured_rect;
        ctx.request_repaint();
    }
    if add.is_some() || jump.is_some() {
        s.error.clear();
    }
    if assign {
        s.error.clear();
        s.assigned_artboards = None;
        s.assigned_announce = false;
        let params = serde_json::json!({"indices": picked, "characters": s.assign_characters, "useArtboardNames": s.assign_use_names, "autoSpace": s.auto_space});
        match app.run("document.assignFontGlyphs", params) {
            Ok(result) => {
                let unchecked = result["uncheckedGlyphs"].as_str().unwrap_or_default().to_owned();
                s.assigned_artboards =
                    result["renamed"].as_array().zip(app.session.active()).map(|(items, state)| (state.revision, items.len(), unchecked));
                s.assigned_announce = s.assigned_artboards.is_some();
                if result["changed"] == true {
                    s.suggestion = None;
                }
                if s.assign_use_names {
                    s.sequence.clear();
                    s.assign_use_names = false;
                    s.saved = app.session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned();
                }
            }
            Err(error) => {
                s.error = error.strip_prefix("invalid parameters for `document.assignFontGlyphs`: ").unwrap_or(&error).to_owned();
            }
        }
        ctx.request_repaint();
    }
    if let Some(ch) = add {
        match add_glyph_artboard(app, ch, s.auto_space) {
            Ok(index) => jump = Some(index),
            Err(error) => s.error = error,
        }
    }
    if std::mem::take(&mut s.add_all_missing) {
        s.error.clear();
        let required = if s.coverage.is_empty() { &s.sample } else { &s.coverage };
        match add_glyph_artboards(app, required, s.auto_space) {
            Ok(first) => jump = first,
            Err(error) => s.error = error,
        }
    }
    if let Some(index) = jump {
        match app.run("view.goToArtboard", serde_json::json!({"index": index})) {
            Ok(_) => {
                s.opened_glyph = app.session.active().and_then(|state| state.doc.artboards.get(index)).map(|board| board.id);
                ctx.request_repaint();
            }
            Err(error) => s.error = error,
        }
    }
    if let Some(ext) = action {
        s.perform_action(app, ext);
    }
    apply_collection_action(app, &ctx, collection_action, open);
    apply_coverage_action(app, &mut s, &ctx, coverage_action, open);
    if !open {
        app.ui.font_import_pick = None;
        app.ui.font_import_collection = None;
        app.ui.font_import_coverage = None;
        clear_panel_error(app);
    }
    s.open = open;
    app.ui.font_studio = Some(s);
}

fn add_glyph_artboard(app: &mut VectorcraftApp, ch: char, auto_space: bool) -> Result<usize, String> {
    finish_edits_before_glyph_artboards(app, "document.addGlyphArtboard")?;
    let value = app.run("document.addGlyphArtboard", serde_json::json!({"character": ch, "autoSpace": auto_space}))?;
    value["index"].as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| "Missing glyph artboard index.".into())
}

/// Adds an artboard for every missing character and returns the first new artboard's index, if any.
fn add_glyph_artboards(app: &mut VectorcraftApp, characters: &str, auto_space: bool) -> Result<Option<usize>, String> {
    finish_edits_before_glyph_artboards(app, "document.addGlyphArtboards")?;
    let value = app.run("document.addGlyphArtboards", serde_json::json!({"characters": characters, "autoSpace": auto_space}))?;
    Ok(value["indices"].get(0).and_then(serde_json::Value::as_u64).and_then(|i| usize::try_from(i).ok()))
}

fn finish_edits_before_glyph_artboards(app: &mut VectorcraftApp, command: &str) -> Result<(), String> {
    let uid = app.session.active().ok_or("Open a document first.")?.uid;
    let document_changed = "The active document changed. Add the glyph artboard again.";
    // Finish tool work and keep typing before reading the artwork bounds.
    app.wait_for_tool_edit(command);
    if app.session.active().is_none_or(|state| state.uid != uid) {
        return Err(document_changed.into());
    }
    app.keep_typing()?;
    app.session.active().filter(|state| state.uid == uid).ok_or(document_changed)?;
    Ok(())
}

/// The audit found no issues and every check ran.
fn audit_passed(audit: &vectorcraft_engine::font_export::OutlineAudit) -> bool {
    audit.issues.is_empty()
        && audit.named_issues.is_empty()
        && audit.variation_error.is_none()
        && audit.weight_error.is_none()
        && audit.component_error.is_none()
}

/// Lists the outline check's findings one glyph per row and returns the artboard to open.
fn show_outline_audit(
    ui: &mut egui::Ui,
    audit: &vectorcraft_engine::font_export::OutlineAudit,
    page: &mut usize,
    announce_next: &mut bool,
    lang: crate::i18n::Lang,
) -> Option<usize> {
    let tr = |text| crate::i18n::tr(lang, text);
    let mut glyphs: Vec<(char, usize, Vec<&vectorcraft_engine::font_export::OutlineIssue>)> = Vec::new();
    for issue in &audit.issues {
        match glyphs.last_mut() {
            Some((ch, _, issues)) if *ch == issue.character => issues.push(issue),
            _ => glyphs.push((issue.character, issue.index, vec![issue])),
        }
    }
    let mut named: Vec<(&str, usize, Vec<&vectorcraft_engine::font_export::NamedOutlineIssue>)> = Vec::new();
    for issue in &audit.named_issues {
        match named.last_mut() {
            Some((name, _, issues)) if *name == issue.glyph => issues.push(issue),
            _ => named.push((&issue.glyph, issue.index, vec![issue])),
        }
    }
    let total_glyphs = glyphs.len() + named.len();
    let total_issues = audit.issues.len() + audit.named_issues.len();
    let summary = if audit_passed(audit) {
        Some((Tone::Good, tr("No outline issues found.").to_owned()))
    } else if total_glyphs == 0 {
        // The notices below say which checks could not run.
        None
    } else {
        Some((Tone::Neutral, format!("{} {}. {} {}.", tr("Glyphs with outline issues"), total_glyphs, tr("Outline issues"), total_issues)))
    };
    let mut notices: Vec<_> = summary.into_iter().collect();
    for (error, heading) in [
        (&audit.weight_error, "Correct the weight master rules to compare master contours."),
        (&audit.variation_error, "Correct the Unicode variation sequence mappings."),
        // The error can come from a recipe, an anchor or custom glyph metrics, and says what to correct.
        (&audit.component_error, "Some checks of the font settings did not finish."),
    ] {
        if let Some(error) = error {
            let (key, detail) = error.split_once('\n').unwrap_or((error, ""));
            notices.push((Tone::Bad, format!("{} {} {detail}", tr(heading), crate::i18n::tr(lang, key)).trim_end().to_owned()));
        }
    }
    // As with the character set notice, each check is announced once by the pass that shows it.
    if *announce_next && !craft::ui::runtime::measure::active(ui.ctx()) {
        *announce_next = false;
        let messages: Vec<_> = notices.iter().map(|(_, message)| message.as_str()).collect();
        announce(ui.ctx(), messages.join(" "), Politeness::Polite);
    }
    for (tone, message) in notices {
        Notice::new(tone, message).layout(NoticeLayout::Inline).show(ui);
    }
    let mut jump = None;
    ui.push_id("outline-audit", |ui| {
        let range = glyph_page(ui, total_glyphs, page, lang);
        for row in range {
            if let Some((ch, index, issues)) = glyphs.get(row) {
                ui.horizontal_wrapped(|ui| {
                    if glyph_button(ui, *ch, tr("Go to glyph artboard"), true).clicked() {
                        jump = Some(*index);
                    }
                    let text: Vec<_> = issues
                        .iter()
                        .map(|issue| {
                            let message = crate::i18n::tr(lang, &issue.message);
                            if issue.detail.is_empty() { message.to_owned() } else { format!("{message} {}", issue.detail) }
                        })
                        .collect();
                    ui.label(text.join(" "));
                });
            } else if let Some((name, index, issues)) = named.get(row - glyphs.len()) {
                ui.horizontal_wrapped(|ui| {
                    if Button::new(format!("{name} {}", tr("Go to glyph artboard"))).show(ui).clicked() {
                        jump = Some(*index);
                    }
                    let text: Vec<_> = issues
                        .iter()
                        .map(|issue| {
                            let message = crate::i18n::tr(lang, &issue.message);
                            if issue.detail.is_empty() { message.to_owned() } else { format!("{message} {}", issue.detail) }
                        })
                        .collect();
                    ui.label(text.join(" "));
                });
            }
        }
    });
    jump
}

fn show_spacing_table(ui: &mut egui::Ui, rows: &[vectorcraft_engine::font_export::SpacingGlyph], lang: crate::i18n::Lang) {
    let tr = |text| crate::i18n::tr(lang, text);
    let headings = [
        ("line", "Line", "Line"),
        ("text", "Text", "Sample text"),
        ("gid", "Glyph", "Glyph ID"),
        ("origin", "Origin", "Draw origin"),
        ("advance", "Advance", "Original advance"),
        ("shaped", "Shaped", "Shaped advance"),
        ("gap", "Before", "Gap before"),
        ("left", "Left", "Left bearing"),
        ("right", "Right", "Right bearing"),
    ];
    let columns = headings.map(|(key, label, tip)| ColumnSpec::new(ColumnKey::new(key), tr(label), ColumnWidth::fill(1.0)).tip(tr(tip)));
    let keys: Vec<_> = (0..rows.len()).collect();
    ui.label(tr("Monochrome bearings use TrueType metrics and can differ from visible margins. Color bearings use visible layer bounds."));
    if rows.iter().any(|row| row.estimated_bearings) {
        ui.label(tr("A tilde marks an estimated color bearing."));
    }
    ui.allocate_ui(egui::vec2(ui.available_width(), 180.), |ui| {
        Stack::new().fill().scroll(Scroll::horizontal()).show(ui, |ui, _| {
            ui.set_min_width(720.);
            Table::<usize>::new(tr("Spacing in font units"), columns.to_vec())
                .id(ui.scope_id().with("font-spacing-proof"))
                .max_rows(7)
                .select(SelectMode::Single)
                .show_items(ui, &keyed(&keys, |key| *key), &mut |key, cells| {
                    let row = &rows[*key];
                    let estimate = if row.estimated_bearings { "~" } else { "" };
                    let values = [
                        row.line.to_string(),
                        row.text.clone(),
                        row.glyph_id.to_string(),
                        row.origin.to_string(),
                        row.advance.to_string(),
                        row.shaped_advance.to_string(),
                        row.gap_before.to_string(),
                        format!("{estimate}{}", row.left_bearing),
                        format!("{estimate}{}", row.right_bearing),
                    ];
                    let label = format!("{} {}", tr("Glyph"), row.glyph_id);
                    let mut entry = ListRow::new(label).cells(cells.cells());
                    for ((key, _, _), value) in headings.into_iter().zip(values) {
                        let column = ColumnKey::new(key);
                        entry = entry.cell(column.clone(), value.clone()).cell_tip(column, value);
                    }
                    entry
                });
        });
    });
}

#[cfg(test)]
pub(crate) use tests::ReadLimits;

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, Shape, shapes};
    use vectorcraft_doc::{Appearance, Artboard, Document, Node};
    use vectorcraft_engine::font_export::collect;
    fn app_with_artboards(rects: &[Rect]) -> VectorcraftApp {
        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        for (index, &rect) in rects.iter().enumerate() {
            let mut board = doc.artboards[0].clone();
            board.name = format!("Reference {}", index + 1);
            board.id = doc.next_artboard_id();
            board.rect = rect;
            doc.artboards.push(board);
        }
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        VectorcraftApp::new(session, Default::default())
    }

    #[test]
    fn palette_rows_keep_the_first_case_insensitive_replacement_and_order_unused_keys() {
        let palette = std::collections::BTreeMap::from([
            ("123456".into(), [1, 2, 3]),
            ("ABCDEF".into(), [4, 5, 6]),
            ("abcdef".into(), [7, 8, 9]),
            ("ffffff".into(), [10, 11, 12]),
        ]);
        let colors = [("ABCDEF".into(), [171, 205, 239])];
        let (replacements, stale) = palette_rows(&palette, &colors, true);
        assert_eq!(replacements.get("ABCDEF"), Some(&[4, 5, 6]));
        assert_eq!(replacements.len(), 1);
        assert_eq!(stale, ["123456", "ffffff"]);
        let (replacements, stale) = palette_rows(&palette, &colors, false);
        assert!(stale.is_empty(), "incomplete collection does not mark a replacement unused");
        assert_eq!(replacements.get("ABCDEF"), Some(&[4, 5, 6]));
    }

    #[test]
    fn palette_collection_error_keeps_gradient_replacements() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;
        use std::collections::BTreeMap;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[Rect::new(400., 0., 675., 275.)]);
        let id = app.run("shape.rectangle", serde_json::json!({"x":425,"y":25,"width":200,"height":200}))?["id"].clone();
        app.run("paint.setStroke", serde_json::json!({"ids":[id],"none":true}))?;
        app.run(
            "paint.setFill",
            serde_json::json!({"ids":[id],"gradient":{
                "kind":"linear","start":[425,125],"end":[625,125],
                "stops":[{"offset":0,"color":"#FF0000"},{"offset":1,"color":"#0000FF"}]
            }}),
        )?;
        let doc = app.session.active().ok_or("Expected font drawing")?.doc.clone();
        app.ui.font_studio = Some(Studio {
            sequence: "A".into(),
            features: Features {
                layers: "A=B@gradient".into(),
                palettes: vec![BTreeMap::from([("FF0000".into(), [0, 255, 0]), ("123456".into(), [1, 2, 3])])],
                preview_palette: 1,
                ..Default::default()
            },
            ..Default::default()
        });
        let mut panel = Panel::showing(app, move |app, ui| {
            if let Some(studio) = app.ui.font_studio.as_mut() {
                edit_palettes(ui, studio, &doc, crate::i18n::Lang::EN);
            }
        });
        panel.room(egui::vec2(800., 1000.));
        panel.click("Color palettes");
        panel.frame();
        assert!(panel.shows_assertive_alert("Enter one character for each artboard, in artboard order."));
        assert!(!panel.shows("Remove unused replacement #FF0000"));
        assert!(!panel.shows("Remove unused replacement #123456"));
        panel.app().ui.font_studio.as_mut().ok_or("Expected font studio")?.sequence = "AB".into();
        panel.frame();
        assert!(!panel.shows("Enter one character for each artboard, in artboard order."));
        assert!(!panel.shows("Remove unused replacement #FF0000"));
        assert!(panel.shows("Remove unused replacement #123456"));
        {
            let app = panel.app();
            let studio = app.ui.font_studio.as_ref().ok_or("Expected font studio")?;
            assert_eq!(studio.features.palettes[0]["FF0000"], [0, 255, 0]);
        }
        // The source can also be empty while the user is editing it or temporarily unmapped.
        for source in ['A', 'C'] {
            panel.app().ui.font_studio.as_mut().ok_or("Expected font studio")?.features.layers = format!("A={source}@gradient");
            panel.frame();
            assert!(panel.shows_assertive_alert(&format!("Draw a gradient on the layer artboard. {source}")));
            assert!(!panel.shows("Remove unused replacement #FF0000"));
            assert!(!panel.shows("Remove unused replacement #123456"));
        }
        Ok(())
    }

    #[test]
    fn palette_colors_cache_tracks_revision_and_font_inputs() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let id = app.run("shape.rectangle", serde_json::json!({"x":25,"y":25,"width":200,"height":200}))?["id"].clone();
        app.run("paint.setStroke", serde_json::json!({"ids":[id],"none":true}))?;
        app.run(
            "paint.setFill",
            serde_json::json!({"ids":[id],"gradient":{
                "kind":"linear","start":[25,125],"end":[225,125],
                "stops":[{"offset":0,"color":"#FF0000"},{"offset":1,"color":"#0000FF"}]
            }}),
        )?;
        let mut doc = (*app.session.active().ok_or("Expected font drawing")?.doc).clone();
        let mut studio =
            Studio { sequence: "A".into(), features: Features { layers: "A=A@gradient".into(), ..Default::default() }, ..Default::default() };
        studio.refresh_palette_colors(&doc);
        assert!(studio.palette_colors.as_ref().unwrap().error.is_none());
        // A changed drawing with the same revision simulates another frame: collection is not rerun.
        let mut another = doc.artboards[0].clone();
        another.id = doc.next_artboard_id();
        doc.artboards.push(another);
        studio.refresh_palette_colors(&doc);
        assert!(studio.palette_colors.as_ref().unwrap().error.is_none());
        studio.revision += 1;
        studio.refresh_palette_colors(&doc);
        assert!(studio.palette_colors.as_ref().unwrap().error.is_some());
        studio.sequence = "AB".into();
        studio.refresh_palette_colors(&doc);
        assert!(studio.palette_colors.as_ref().unwrap().error.is_none());
        studio.baseline = Some(700);
        studio.refresh_palette_colors(&doc);
        assert_eq!(studio.palette_colors.as_ref().unwrap().baseline, 700);
        studio.features.layers = "A=B#112233".into();
        studio.refresh_palette_colors(&doc);
        assert_eq!(studio.palette_colors.as_ref().unwrap().colors, [("112233".into(), [17, 34, 51])]);
        Ok(())
    }

    #[test]
    fn feature_file_picker_updates_only_the_original_unchanged_draft_and_exports_it() {
        let mut app = app_with_artboards(&[Rect::new(350., 0., 625., 275.)]);
        let uid = app.session.active().unwrap().uid;
        let revision = app.session.active().unwrap().revision;
        let picker = crate::tests::picks::scripted_browser(&mut app);
        let mut studio = Studio { open: true, uid: Some(uid), sequence: "AV".into(), pairs: "AV -20".into(), ..Default::default() };
        studio.perform_action(&mut app, "fea-import");
        app.ui.font_studio = Some(studio);
        assert_eq!(picker.requests()[0].filters[0].extensions, ["fea"]);
        picker.answer_contents(&[("rules.fea", b"feature kern { pos A V -80; } kern;")]);
        file_asks::poll(&mut app);
        let mut studio = app.ui.font_studio.take().unwrap();
        assert_eq!(studio.pairs, "AV -80");
        assert_eq!(app.session.active().unwrap().revision, revision);
        assert!(!app.session.active().unwrap().doc.unknown.contains_key(KEY));

        studio.perform_action(&mut app, "fea-export");
        assert!(studio.error.is_empty(), "{}", studio.error);
        app.ui.font_studio = Some(studio);
        picker.answer_saved("rules.fea", None);
        file_asks::poll(&mut app);
        let exported = String::from_utf8(picker.file("rules.fea").unwrap()).unwrap();
        let mut roundtrip = app.ui.font_studio.as_ref().unwrap().feature_file_params();
        roundtrip["source"] = serde_json::json!(exported);
        let imported = app.run("document.importFontFeatures", roundtrip).unwrap();
        assert_eq!(imported["pairs"], "AV -80");

        let mut studio = app.ui.font_studio.take().unwrap();
        studio.perform_action(&mut app, "fea-import");
        studio.pairs = "AV -30".into();
        app.ui.font_studio = Some(studio);
        picker.answer_contents(&[("rules.fea", b"feature kern { pos A V -90; } kern;")]);
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_studio.as_ref().unwrap().pairs, "AV -30");
        assert!(app.ui.font_import_error.as_deref().unwrap().contains("font project changed"));
    }

    /// A failed feature file export names itself in the panel, an import failure after it names no export, and a
    /// canceled picker shows nothing.
    #[test]
    fn feature_file_failures_tell_the_export_from_an_import() -> Result<(), String> {
        use crate::i18n::Lang;

        for browser in [true, false] {
            let mut app = app_with_artboards(&[Rect::new(350., 0., 625., 275.)]);
            let uid = app.session.active().map(|st| st.uid);
            let picker = if browser { crate::tests::picks::scripted_browser(&mut app) } else { crate::tests::picks::scripted(&mut app) };
            let mut studio = Studio { open: true, uid, sequence: "AV".into(), pairs: "AV -20".into(), ..Default::default() };
            app.ui.font_studio = Some(Studio { open: true, uid, ..Default::default() });

            studio.perform_action(&mut app, "fea-export");
            assert!(studio.error.is_empty(), "browser={browser}: {}", studio.error);
            picker.fail("Could not save the file.");
            file_asks::poll(&mut app);
            let error = app.ui.font_import_error.as_deref().ok_or("Missing export error")?;
            let shown = panel_error_text(Lang::EN, app.ui.font_import_error_export, error);
            assert_eq!(shown, "OpenType features export failed: Could not save the file.", "browser={browser}");

            studio.perform_action(&mut app, "fea-import");
            assert!(app.ui.font_import_error.is_none(), "browser={browser}: a new import clears the error");
            picker.fail("Could not open the file.");
            file_asks::poll(&mut app);
            let error = app.ui.font_import_error.as_deref().ok_or("Missing import error")?;
            let shown = panel_error_text(Lang::EN, app.ui.font_import_error_export, error);
            assert_eq!(shown, "Could not open the file.", "browser={browser}: an import error names no export");
            assert!(app.ui.scroll_to_font_import_error, "browser={browser}");

            for action in ["fea-import", "fea-export"] {
                studio.perform_action(&mut app, action);
                picker.cancel();
                file_asks::poll(&mut app);
                assert!(app.ui.font_import_error.is_none(), "browser={browser}: canceling {action} stays silent");
            }
        }
        Ok(())
    }

    #[test]
    fn outline_audit_passes_only_when_every_check_ran() {
        let clean = vectorcraft_engine::font_export::OutlineAudit::default();
        assert!(audit_passed(&clean));
        let weight = vectorcraft_engine::font_export::OutlineAudit { weight_error: Some("Bad rule.".into()), ..clean.clone() };
        assert!(!audit_passed(&weight));
        let components = vectorcraft_engine::font_export::OutlineAudit { component_error: Some("Bad recipe.".into()), ..clean };
        assert!(!audit_passed(&components));
    }

    #[test]
    fn missing_glyph_artboard_fits_in_a_narrow_strip() -> Result<(), String> {
        let limit = vectorcraft_doc::MAX_COORD;
        let mut app = app_with_artboards(&[
            Rect::new(-limit, -limit, -144., -144.),
            Rect::new(144., -limit, limit, -144.),
            Rect::new(-limit, 144., -144., limit),
            Rect::new(144., 144., limit, limit),
        ]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.artboards[0].rect = Rect::new(-900., -900., -625., -625.);
        // The first fallback candidate starts at the left end of the horizontal strip.
        let pasteboard_art = Rect::new(-limit + 80., -20., -limit + 120., 20.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(pasteboard_art), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        let index = add_glyph_artboard(&mut app, 'B', false)?;
        let doc = &app.session.active().ok_or("Missing document")?.doc;
        let boards = &doc.artboards;
        let board = &boards[index];
        assert_eq!(board.name, "U+0042");
        assert_eq!(board.rect.size(), boards[0].rect.size());
        assert!(boards[..index].iter().all(|existing| existing.rect.intersect(board.rect).area() <= 0.));
        assert!(collect(doc, "", 800)?[&'B'].0.is_empty(), "the new glyph captured pasteboard artwork");
        assert!(!board.rect.contains(pasteboard_art.center()));
        Ok(())
    }

    #[test]
    fn missing_glyph_artboard_prefers_the_existing_layout_gap() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        add_glyph_artboard(&mut app, 'B', false)?;
        let boards = &app.session.active().ok_or("Missing document")?.doc.artboards;
        assert_eq!(boards[1].rect.x0 - boards[0].rect.x1, vectorcraft_doc::ARTBOARD_GAP);

        let limit = vectorcraft_doc::MAX_COORD;
        let mut app = app_with_artboards(&[Rect::new(limit - 300., 0., limit, 300.)]);
        let index = add_glyph_artboard(&mut app, 'B', false)?;
        let boards = &app.session.active().ok_or("Missing document")?.doc.artboards;
        let rect = boards[index].rect;
        let source = boards[0].rect;
        let gaps = [rect.x0 - source.x1, source.x0 - rect.x1, rect.y0 - source.y1, source.y0 - rect.y1];
        assert!(gaps.contains(&vectorcraft_doc::ARTBOARD_GAP));
        assert!(boards[..index].iter().all(|existing| existing.rect.intersect(rect).area() <= 0.));
        Ok(())
    }

    #[test]
    fn missing_glyph_artboard_reports_a_full_canvas() -> Result<(), String> {
        let limit = vectorcraft_doc::MAX_COORD;
        let mut app = app_with_artboards(&[
            Rect::new(-limit, -limit, -144., -144.),
            Rect::new(144., -limit, limit, -144.),
            Rect::new(-limit, 144., -144., limit),
            Rect::new(144., 144., limit, limit),
        ]);
        let before = {
            let state = app.session.active_mut().ok_or("Missing document")?;
            let doc = std::sync::Arc::make_mut(&mut state.doc);
            doc.artboards[0].rect = Rect::new(-900., -900., -600., -600.);
            doc.artboards.clone()
        };
        assert_eq!(
            add_glyph_artboard(&mut app, 'B', false).as_ref().map_err(String::as_str),
            Err("There is no room on the canvas for the glyph artboard.")
        );
        assert_eq!(app.session.active().ok_or("Missing document")?.doc.artboards, before);
        Ok(())
    }

    #[test]
    fn spacing_proof_survives_a_failed_export() -> Result<(), String> {
        let mut app = app_with_artboards(&[Rect::new(300., 0., 575., 275.)]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.artboards[1].name = "B".into();
        let layer = doc.layers[0].id;
        for left in [20., 320.] {
            let shape = shapes::rectangle(Rect::new(left, 50., left + 210., 200.));
            let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
            doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        }
        let mut studio = Studio {
            family: "Proof".into(),
            sample: "A".into(),
            features: Features { weight_masters: "A=B".into(), ..Default::default() },
            ..Default::default()
        };
        studio.perform_action(&mut app, "spacing");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert!(studio.spacing.as_ref().is_some_and(|rows| !rows.is_empty()));
        assert!(studio.preview.is_some());
        studio.perform_action(&mut app, "svg");
        assert_eq!(studio.error, "Use a binary font format to preserve OpenType features.");
        assert!(studio.spacing.as_ref().is_some_and(|rows| !rows.is_empty()));
        assert!(studio.preview.is_some());

        studio.perform_action(&mut app, "validate");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert!(studio.spacing.is_some());
        assert!(studio.preview.is_some());

        studio.kern_left = "A".into();
        studio.kern_right = "A".into();
        studio.kern_delta = -20;
        studio.perform_action(&mut app, "kern-group");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(studio.pairs, "AA -20");
        assert!(studio.spacing.is_none() && studio.preview.is_none());
        Ok(())
    }

    #[test]
    fn png_proof_checks_the_sample_before_asking_for_a_file() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let picker = crate::tests::picks::scripted(&mut app);
        let mut studio = Studio { family: "Proof".into(), sample: "A\n".repeat(21), ..Default::default() };
        app.ui.font_import_error = Some("Could not show the save dialog.".into());
        studio.perform_action(&mut app, "png");
        assert!(app.ui.font_import_error.is_none());
        assert_eq!(studio.error, "Use 1 to 20 proof lines of up to 80 characters each.");
        assert!(picker.requests().is_empty());

        studio.sample = format!("A\n{}", "é".repeat(81));
        studio.perform_action(&mut app, "png");
        assert!(!studio.error.is_empty());
        assert!(picker.requests().is_empty());

        studio.sample = format!("{}{}", "A\r\n".repeat(19), "é".repeat(80));
        studio.perform_action(&mut app, "png");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().len(), 1);
        picker.cancel();
        file_asks::poll(&mut app);
        assert!(picker.written().is_empty());

        studio.sample = "A".repeat(81);
        studio.perform_action(&mut app, "png");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().len(), 2);
        Ok(())
    }

    /// PDF Specimen refuses a sample over its limits before it asks for a file, a single line over 80 characters
    /// included, and asks for a file for a sample at the limits.
    #[test]
    fn pdf_specimen_checks_the_sample_before_asking_for_a_file() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let picker = crate::tests::picks::scripted(&mut app);
        let mut studio = Studio { family: "Proof".into(), ..Default::default() };
        for sample in ["A\n".repeat(21), format!("A\n{}", "é".repeat(81)), "A".repeat(81)] {
            studio.sample = sample;
            studio.perform_action(&mut app, "pdf");
            assert!(picker.requests().is_empty(), "no file is asked for with {:?}", studio.sample);
            assert_eq!(studio.error, "Use 1 to 20 proof lines of up to 80 characters each.");
        }

        studio.sample = format!("{}{}", "A\r\n".repeat(19), "é".repeat(80));
        studio.perform_action(&mut app, "pdf");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().len(), 1);
        Ok(())
    }

    #[test]
    fn web_font_package_checks_the_sample_and_saves_one_archive() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 50., 230., 200.)), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        // The desktop export runs after the picker, so the sample is checked first. Unlike a PNG
        // proof, the specimen does not shorten a single long line.
        let mut desktop = app_with_artboards(&[]);
        let desktop_picker = crate::tests::picks::scripted(&mut desktop);
        let mut studio = Studio { family: "Proof".into(), sample: "A".repeat(81), ..Default::default() };
        studio.perform_action(&mut desktop, "web");
        assert_eq!(studio.error, "Use 1 to 20 proof lines of up to 80 characters each.");
        assert!(desktop_picker.requests().is_empty());
        // A desktop export that fails after the picker also shows in the open panel.
        desktop.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        studio.sample = "A".into();
        studio.perform_action(&mut desktop, "web");
        assert!(studio.error.is_empty(), "{}", studio.error);
        desktop.run("shape.rectangle", serde_json::json!({"x": 0, "y": 0, "width": 20, "height": 20}))?;
        desktop_picker.answer_saved("/tmp/Proof-Regular-web.zip", None);
        file_asks::poll(&mut desktop);
        assert_eq!(desktop.ui.font_import_error.as_deref(), Some("The document changed. Export the font again."));
        studio.sample = "A".repeat(81);

        let picker = crate::tests::picks::scripted_web(&mut app);
        studio.perform_action(&mut app, "web");
        assert_eq!(studio.error, "Use 1 to 20 proof lines of up to 80 characters each.");
        assert!(picker.requests().is_empty());
        studio.sample = "A\nA".into();
        studio.perform_action(&mut app, "web");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().len(), 1);
        picker.answer_saved("Proof-Regular-web.zip", None);
        file_asks::poll(&mut app);
        let zip = picker.file("Proof-Regular-web.zip").ok_or("Missing package")?;
        let archive = vectorcraft_engine::cmd::fileio::zip::Archive::open(&zip, 4).map_err(|e| format!("{e:?}"))?;
        for name in ["Proof-Regular.woff2", "Proof-Regular.woff", "Proof-Regular.css", "Proof-Regular.html"] {
            assert!(archive.contains(name), "{name}");
        }
        let html = archive.read("Proof-Regular.html", 1 << 20).map_err(|e| format!("{e:?}"))?.ok_or("Missing specimen")?;
        assert!(String::from_utf8_lossy(&html).contains("<p dir=\"auto\">A</p>\n<p dir=\"auto\">A</p>"));

        // With the status bar hidden, the open panel still shows a failed save.
        app.ui.status_bar = false;
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        studio.perform_action(&mut app, "web");
        picker.fail("Could not save Proof-Regular-web.zip");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some("Could not save Proof-Regular-web.zip"));
        Ok(())
    }

    #[test]
    fn browser_csv_saves_the_displayed_rows() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        let shape = shapes::rectangle(Rect::new(20., 50., 230., 200.));
        let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        let picker = crate::tests::picks::scripted_web(&mut app);
        let mut studio = Studio { family: "Proof".into(), sample: "A".into(), ..Default::default() };
        studio.build(&mut app, "spacing")?;
        let expected = vectorcraft_engine::font_export::spacing_csv(studio.spacing.as_deref().ok_or("Missing spacing rows")?);
        // A different sample would produce different bytes if this action rebuilt the proof.
        studio.sample = "AA".into();
        studio.build(&mut app, "csv")?;
        picker.answer_saved("spacing.csv", None);
        file_asks::poll(&mut app);
        assert_eq!(picker.file("spacing.csv"), Some(expected));

        // With the status bar hidden, the open panel still shows the failure.
        app.ui.status_bar = false;
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        studio.build(&mut app, "csv")?;
        picker.fail("Could not save spacing.csv");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "Could not save spacing.csv");
        assert_eq!(app.ui.font_import_error.as_deref(), Some("Could not save spacing.csv"));
        assert!(app.ui.scroll_to_font_import_error, "a failed CSV save scrolls to its error");
        assert!(studio.spacing.is_some());

        studio.build(&mut app, "csv")?;
        assert!(app.ui.font_import_error.is_none());
        picker.answer_saved("spacing.csv", None);
        file_asks::poll(&mut app);
        assert!(app.ui.font_import_error.is_none());

        studio.spacing = None;
        assert!(studio.build(&mut app, "csv").is_err());
        assert_eq!(picker.requests().len(), 3);
        Ok(())
    }

    #[test]
    fn saved_ufoz_shows_an_omitted_metric_in_the_open_panel() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        // The curve's control point rises past 65,535 font units above the baseline; the foot keeps
        // the outline's center on the artboard and its descent within range.
        let mut tall = craft_geom::BezPath::new();
        tall.move_to((20., 220.));
        tall.quad_to((125., -29_780.), (230., 220.));
        tall.close_path();
        tall.extend(Rect::new(20., 14_920., 230., 15_220.).to_path(0.1));
        let tall_id = doc.alloc_id();
        let node = Node::path(tall_id, craft_geom::PathData::from_bezpath(&tall), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        let picker = crate::tests::picks::scripted_web(&mut app);
        app.ui.status_bar = false;
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let mut studio = Studio { family: "Tall".into(), sample: "A".into(), ..Default::default() };
        studio.build(&mut app, "ufoz")?;
        assert!(app.ui.font_import_error.is_none(), "the panel waits for the save");
        picker.answer_saved("Tall-Regular.ufoz", None);
        file_asks::poll(&mut app);
        assert!(picker.file("Tall-Regular.ufoz").is_some());
        let uid = app.session.active().map(|st| st.uid).ok_or("Missing document")?;
        assert_eq!(
            app.ui.font_export_warnings.get(&uid).map(Vec::as_slice),
            Some(&["UFOZ omits Windows ascent above 65,535 font units.".to_owned()][..]),
            "the warning belongs to the exporting drawing"
        );
        assert!(app.ui.font_import_error.is_none(), "an export warning is not an import error");
        assert_eq!(app.ui.status, "UFOZ omits Windows ascent above 65,535 font units.", "the status bar shows the warning");

        // A later save that omits nothing clears the warning.
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.remove(tall_id).map_err(|e| e.to_string())?;
        let short = Rect::new(20., 20., 230., 220.).to_path(0.1);
        let node = Node::path(doc.alloc_id(), craft_geom::PathData::from_bezpath(&short), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        studio.build(&mut app, "ufoz")?;
        picker.answer_saved("Short-Regular.ufoz", None);
        file_asks::poll(&mut app);
        assert!(picker.file("Short-Regular.ufoz").is_some());
        assert!(!app.ui.font_export_warnings.contains_key(&uid), "a clean save clears the earlier warning");
        assert_eq!(app.ui.status, "", "a clean save clears the status bar's export warning");

        // A clean save leaves a newer status message alone.
        app.ui.font_export_status = Some(("UFOZ omits Windows ascent above 65,535 font units.".into(), app.ui.status_sets));
        app.status("Newer message");
        studio.build(&mut app, "ufoz")?;
        picker.answer_saved("Short-Regular.ufoz", None);
        file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "Newer message", "a newer status message stays");
        Ok(())
    }

    #[test]
    fn desktop_font_export_rejects_a_tool_edit_started_during_the_picker() -> Result<(), String> {
        use serde_json::json;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        let mut app = app_with_artboards(&[]);
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20}))?;
        }
        app.run("select.all", json!({}))?;
        let picker = crate::tests::picks::scripted(&mut app);
        let mut studio = Studio { family: "Proof".into(), sample: "A".into(), ..Default::default() };
        studio.build(&mut app, "csv")?;
        let revision = app.session.active().map(|state| state.revision);

        let view = app.view_info();
        app.session.select_tool("shapeBuilder", view).map_err(|e| e.to_string())?;
        app.session.pointer(&PointerEvent::new(PointerKind::Move, 15., 10.), view).map_err(|e| e.to_string())?;
        app.session.tool_poll(view, true).map_err(|e| e.to_string())?;
        for kind in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 15., 10.), view).map_err(|e| e.to_string())?;
        }
        assert!(app.session.tool_editing());
        assert_eq!(app.session.active().map(|state| state.revision), revision);

        let folder = crate::tests_folder::Folder::new("desktop-font-tool-edit");
        let path = folder.join("spacing.csv");
        picker.answer_saved(path.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);

        assert_eq!(app.ui.status, "Finish the current tool edit before working with the font.");
        assert!(!path.exists());
        Ok(())
    }

    fn family_drawing(app: &mut VectorcraftApp, style: &str) -> Result<Studio, String> {
        family_drawing_named(app, "Poster", style)
    }

    fn family_drawing_named(app: &mut VectorcraftApp, family: &str, style: &str) -> Result<Studio, String> {
        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 50., 230., 200.)), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|e| e.to_string())?;
        app.session.add_document(doc, None);
        app.run("document.setFontSettings", serde_json::json!({"family":family,"features":{"style":style}}))?;
        let saved = app.session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned().ok_or("Missing font settings")?;
        let mut studio: Studio = serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
        studio.saved = Some(saved);
        Ok(studio)
    }

    /// The face count of a TTC or OTC file, or `None` when a face's table directory or one of its
    /// tables lies outside the file.
    fn face_count(data: &[u8]) -> Option<u32> {
        let u32_at = |at: usize| Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?));
        let u16_at = |at: usize| Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?));
        if !data.starts_with(b"ttcf") {
            return None;
        }
        let count = u32_at(8)?;
        for face in 0..count as usize {
            let directory = u32_at(12 + face * 4)? as usize;
            for table in 0..usize::from(u16_at(directory + 4)?) {
                let record = directory + 12 + table * 16;
                let (offset, length) = (u32_at(record + 8)? as usize, u32_at(record + 12)? as usize);
                data.get(offset..offset.checked_add(length)?)?;
            }
        }
        Some(count)
    }

    #[test]
    fn family_collection_suggests_a_usable_file_name() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing_named(&mut app, "CON", "bold")?;
        let mut studio = family_drawing_named(&mut app, "CON", "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);
        studio.perform_action(&mut app, "ttc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().last().and_then(|r| r.file_name.clone()).as_deref(), Some("CON-.ttc"));
        assert_eq!(picker.requests().last().and_then(|r| r.suggested_extension.clone()).as_deref(), Some("ttc"));
        Ok(())
    }

    #[test]
    fn family_collection_saves_the_open_family_styles() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut app, "bold")?;
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);

        studio.pairs = "AA -20".into();
        studio.perform_action(&mut app, "ttc");
        assert_eq!(studio.error, "Save Settings before exporting a family collection.");
        assert!(picker.requests().is_empty());
        studio.pairs.clear();

        let folder = crate::tests_folder::Folder::new("font-family-collection");
        let path = folder.join("Poster.ttc");
        studio.perform_action(&mut app, "ttc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        picker.answer_saved(path.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        assert_eq!(face_count(&data), Some(2));

        // With the status bar hidden, the open panel also shows a failed export.
        app.ui.status_bar = false;
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let changed = folder.join("Changed.ttc");
        studio.perform_action(&mut app, "ttc");
        app.run("shape.rectangle", serde_json::json!({"x": 0, "y": 0, "width": 20, "height": 20}))?;
        picker.answer_saved(changed.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "The drawings changed. Export the family collection again.");
        assert_eq!(app.ui.font_import_error.as_deref(), Some("The drawings changed. Export the family collection again."));
        assert!(!changed.exists());
        studio.perform_action(&mut app, "ttc");
        assert!(app.ui.font_import_error.is_none());
        picker.fail("Could not show the save dialog");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some("Could not show the save dialog"));

        let picker = crate::tests::picks::scripted_web(&mut app);
        studio.saved = app.session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned();
        studio.perform_action(&mut app, "otc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert!(app.ui.font_import_error.is_none());
        picker.answer_saved("Poster.otc", None);
        file_asks::poll(&mut app);
        let data = picker.file("Poster.otc").ok_or("Missing collection")?;
        assert_eq!(face_count(&data), Some(2));

        studio.perform_action(&mut app, "ttc");
        picker.fail("Could not save Poster.ttc");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some("Could not save Poster.ttc"));
        Ok(())
    }

    #[test]
    fn family_collection_asks_to_save_another_members_draft() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut bold = family_drawing(&mut app, "bold")?;
        let bold_uid = app.session.active().map(|st| st.uid).ok_or("Missing Bold drawing")?;
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);

        // Bold's kerning was edited and not saved before Regular became the active drawing.
        bold.pairs = "AA -20".into();
        app.ui.font_drafts.insert(bold_uid, bold.clone());
        studio.perform_action(&mut app, "ttc");
        assert_eq!(studio.error, "Save Settings before exporting a family collection.\n(Bold drawing)");
        assert!(picker.requests().is_empty());

        // A draft that differs from its saved settings only in the proof sample does not stop the export.
        bold.pairs.clear();
        bold.sample = "Proof".into();
        app.ui.font_drafts.insert(bold_uid, bold);
        studio.sample = "Proof".into();
        studio.perform_action(&mut app, "ttc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        assert_eq!(picker.requests().len(), 1);
        Ok(())
    }

    #[test]
    fn family_collection_shows_a_face_error_in_the_panel_without_the_command_prefix() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut app, "bold")?;
        // The saved settings stay, but no artboard of the Bold drawing maps to a character any more.
        app.run("artboard.rename", serde_json::json!({"indices": [0], "name": "Notes"}))?;
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let folder = crate::tests_folder::Folder::new("font-family-collection-face-error");
        let path = folder.join("Poster.ttc");
        studio.perform_action(&mut app, "ttc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        picker.answer_saved(path.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);
        let error = app.ui.font_import_error.clone().unwrap_or_default();
        assert!(error.ends_with("(Bold drawing)"), "{error}");
        let (message, _) = error.split_once('\n').ok_or_else(|| format!("missing detail line: {error}"))?;
        assert!(!message.contains("invalid parameters") && !message.contains("Bold"), "{error}");
        assert!(app.ui.status.contains("(Bold drawing)"), "{}", app.ui.status);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn panel_errors_keep_a_quoted_detail_line_as_entered() {
        use crate::i18n::LangExt;
        let de = crate::i18n::Lang::from_code("de").unwrap_or(crate::i18n::Lang::EN);
        assert_eq!(error_text(de, "Cancel\nCancel"), "Abbrechen Cancel");
        assert_eq!(error_text(de, "Cancel\n(Bold drawing)"), "Abbrechen (Bold drawing)");
        assert_eq!(error_text(de, "Cancel\nCancel (Bold drawing)"), "Abbrechen Cancel (Bold drawing)");
        assert_eq!(error_text(de, "Cancel"), "Abbrechen");
    }

    #[test]
    fn family_collection_follows_its_drawings_when_other_tabs_close() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.add_document(Document::new(100., 100.), None);
        family_drawing(&mut app, "bold")?;
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let folder = crate::tests_folder::Folder::new("font-family-collection-tabs");

        // Closing an unrelated tab before the answer moves the members' indices only.
        let path = folder.join("Poster.ttc");
        studio.perform_action(&mut app, "ttc");
        assert!(app.session.close_document(0));
        picker.answer_saved(path.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);
        assert!(app.ui.font_import_error.is_none(), "{:?}", app.ui.font_import_error);
        assert_eq!(face_count(&std::fs::read(&path).map_err(|e| e.to_string())?), Some(2));

        // Closing the drawing the export started from shows the failure in the panel.
        let closed = folder.join("Closed.ttc");
        studio.perform_action(&mut app, "ttc");
        let active = app.session.active_index().ok_or("Missing active drawing")?;
        assert!(app.session.close_document(active));
        picker.answer_saved(closed.to_str().ok_or("Missing Unicode path")?, None);
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some("The drawings changed. Export the family collection again."));
        assert!(!closed.exists());

        // A browser save that fails after its drawing closed still shows in the panel.
        let mut studio = family_drawing(&mut app, "italic")?;
        let picker = crate::tests::picks::scripted_web(&mut app);
        studio.perform_action(&mut app, "otc");
        assert!(studio.error.is_empty(), "{}", studio.error);
        let active = app.session.active_index().ok_or("Missing active drawing")?;
        assert!(app.session.close_document(active));
        picker.fail("Could not save Poster.otc");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error.as_deref(), Some("Could not save Poster.otc"));
        Ok(())
    }

    #[test]
    fn desktop_csv_accepts_variable_and_color_fonts() -> Result<(), String> {
        let mut app = app_with_artboards(&[Rect::new(300., 0., 575., 275.)]);
        let state = app.session.active_mut().ok_or("Missing document")?;
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.artboards[1].name = "B".into();
        let layer = doc.layers[0].id;
        for (left, width) in [(20., 210.), (320., 230.)] {
            let shape = shapes::rectangle(Rect::new(left, 50., left + width, 200.));
            let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
            doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        }
        let folder = crate::tests_folder::Folder::new("desktop-spacing-csv");
        let picker = crate::tests::picks::scripted(&mut app);
        for (name, features) in [
            ("variable.csv", Features { weight_masters: "A=B".into(), ..Default::default() }),
            ("color.csv", Features { layers: "A=B#FF0000".into(), ..Default::default() }),
        ] {
            let mut studio = Studio { family: "Proof".into(), sample: "A".into(), features, ..Default::default() };
            studio.build(&mut app, "spacing")?;
            let expected = spacing_csv(studio.spacing.as_deref().ok_or("Missing spacing rows")?);
            studio.build(&mut app, "csv")?;
            let path = folder.join(name);
            picker.answer_saved(path.to_str().ok_or("Missing Unicode path")?, None);
            file_asks::poll(&mut app);
            let actual = std::fs::read(path).map_err(|e| format!("{}: {e}", app.ui.status))?;
            assert_eq!(actual, expected);
        }
        assert_eq!(picker.requests().len(), 2);
        Ok(())
    }

    #[test]
    fn glyph_coverage_names_navigation_and_addition_in_the_tree() {
        use egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        for disabled in [false, true] {
            if disabled {
                doc.unknown.insert(KEY.into(), serde_json::json!({"sequence": "A"}));
            }
            let mut studio = Studio { coverage: "AB".into(), ..Default::default() };
            let mut harness = Harness::builder().build_ui(|ui| {
                coverage_ui(ui, &mut studio, &doc, &FrameGlyphMapping::new(), crate::i18n::Lang::EN);
            });
            harness.get_by_label("Glyph coverage").click();
            harness.run();
            for (label, is_disabled) in [("A  U+0041 Go to glyph artboard", false), ("B  U+0042 Add glyph artboard", disabled)] {
                let button = harness.get_by_label(label);
                assert_eq!(button.accesskit_node().role(), Role::Button);
                assert_eq!(button.accesskit_node().is_disabled(), is_disabled);
            }
        }
    }

    #[test]
    fn glyph_coverage_can_filter_artboards_with_custom_metrics() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[Rect::new(300., 0., 575., 275.)]);
        app.run("artboard.rename", serde_json::json!({"index": 1, "name": "B"}))?;
        for x in [40, 340] {
            app.run("shape.rectangle", serde_json::json!({"x": x, "y": 40, "width": 100, "height": 150}))?;
        }
        app.run(
            "document.setFontSettings",
            serde_json::json!({"family": "Glyph Filters", "features": {"glyphMetrics": {"B": {"advance": 500, "leftBearing": 20}}}}),
        )?;
        app.run("type.createFont", serde_json::json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.));
        panel.click("Glyph coverage");
        panel.advance(1.);
        panel.frame();
        assert!(panel.shows("A  U+0041 Go to glyph artboard"));
        assert!(panel.shows("B  U+0042 Go to glyph artboard"));
        panel.click("Filter glyph artboards");
        panel.frame();
        panel.click("Custom metrics");
        panel.frame();
        assert!(!panel.shows("A  U+0041 Go to glyph artboard"));
        assert!(panel.shows("B  U+0042 Go to glyph artboard"));
        Ok(())
    }

    #[test]
    fn glyph_coverage_combines_audit_filter_and_search_without_stale_findings() -> Result<(), String> {
        use egui_kittest::{Harness, kittest::Queryable};

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        let studio = Studio { glyph_filter: GlyphFilter::EmptyOutline, ..Default::default() };
        let report = vectorcraft_engine::font_export::outline_audit(&doc, "", 800, false, 50, &studio.features)?;
        let matched = std::cell::Cell::new(0);
        let mut harness = Harness::builder().with_size(egui::vec2(640., 1000.)).build_ui_state(
            |ui, studio: &mut Studio| {
                matched.set(filtered_glyphs_ui(ui, studio, &[('A', 0)], crate::i18n::Lang::EN).len());
            },
            studio,
        );
        harness.get_by_label("Run Check Outlines to use this filter.");
        assert_eq!(matched.get(), 0);
        harness.state_mut().audit = Some((0, report));
        harness.run();
        assert!(harness.query_by_label("Run Check Outlines to use this filter.").is_none());
        assert_eq!(matched.get(), 1);
        harness.state_mut().coverage_filter = "U+0042".into();
        harness.run();
        harness.get_by_label("No matching glyph artboards.");
        assert_eq!(matched.get(), 0);
        harness.state_mut().audit = None;
        harness.run();
        harness.get_by_label("Run Check Outlines to use this filter.");
        Ok(())
    }

    #[test]
    fn character_set_picker_checks_built_in_and_custom_sets() {
        let mut studio = Studio { coverage: "xyz".into(), missing_page: 3, ..Default::default() };
        pick_character_set(&mut studio, 6);
        assert_eq!(studio.coverage, "0123456789");
        assert_eq!(studio.missing_page, 0);
        studio.character_sets.insert("Mine".into(), ".,".into());
        pick_character_set(&mut studio, CHARACTER_SETS.len() + 1);
        assert_eq!(studio.coverage, ".,");
        assert_eq!(studio.character_set, CHARACTER_SETS.len() + 1);
        assert_eq!(studio.character_set_name, "Mine", "the name field follows the picked custom set");
        pick_character_set(&mut studio, 0);
        assert_eq!(studio.coverage, ".,", "Typed characters keeps the field");
        assert_eq!(studio.character_set_name, "", "another pick clears the name, so a save does not replace Mine");
    }

    #[test]
    fn character_sets_save_remove_and_add_every_missing_glyph() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "0".into();
        let studio = Studio { coverage: "xyz".into(), character_set_name: "Mine ".into(), ..Default::default() };
        let mut harness = Harness::builder().with_size(egui::vec2(640., 2400.)).build_ui_state(
            |ui, studio: &mut Studio| {
                coverage_ui(ui, studio, &doc, &FrameGlyphMapping::new(), crate::i18n::Lang::EN);
            },
            studio,
        );
        harness.get_by_label("Glyph coverage").click();
        harness.run();
        let disabled = |harness: &Harness<'_, Studio>, label: &str| harness.get_by_label(label).accesskit_node().is_disabled();
        assert!(!disabled(&harness, "Save as character set"));
        assert!(disabled(&harness, "Remove character set"));
        assert!(!disabled(&harness, "Add all missing artboards"));
        save_character_set(harness.state_mut());
        harness.run();
        assert_eq!(harness.state().character_sets.get("Mine").map(String::as_str), Some("xyz"));
        assert_eq!(harness.state().character_set, CHARACTER_SETS.len() + 1);
        assert!(!disabled(&harness, "Remove character set"));
        assert!(!disabled(&harness, "Replace character set"), "the name now names a saved set");
        harness.get_by_label("Character set saved.");
        assert!(
            harness.query_by_label("Mine (custom)").is_some() || harness.query_by_value("Mine (custom)").is_some(),
            "the picker marks a custom set"
        );
        save_character_set(harness.state_mut());
        harness.run();
        harness.get_by_label("Character set replaced.");
        harness.state_mut().coverage = "xyw".into();
        harness.run();
        assert!(harness.query_by_label("Character set replaced.").is_none(), "editing the characters clears the notice");
        save_character_set(harness.state_mut());
        harness.run();
        harness.get_by_label("Character set replaced.");
        harness.get_by_label("Click Save Settings to keep custom character sets with the document.");
        harness.get_by_label("Character set coverage").click();
        harness.run();
        harness.get_by_label("Digits: 1 of 10 mapped, 9 missing");
        harness.get_by_label("Mine: 0 of 3 mapped, 3 missing");
        remove_character_set(harness.state_mut());
        harness.run();
        assert!(harness.state().character_sets.is_empty());
        assert_eq!(harness.state().character_set, 0);
        harness.get_by_label("Character set removed.");
        assert!(harness.query_by_label("Click Save Settings to keep custom character sets with the document.").is_none());
        harness.state_mut().character_set_name = "Greek".into();
        harness.run();
        assert!(disabled(&harness, "Save as character set"), "a built-in set name is taken");
        harness.get_by_label("A built-in character set already uses this name. Greek");
        harness.state_mut().character_set_name = "Spaced".into();
        harness.state_mut().coverage = "x y".into();
        harness.run();
        assert!(disabled(&harness, "Save as character set"));
        harness.get_by_label("Use only characters that can have glyph artboards in a character set. Spaced");
    }

    /// A second save with the same message, while the first notice still shows, is announced again.
    #[test]
    fn every_character_set_save_is_announced() {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { coverage: "xyz".into(), character_set_name: "One".into(), ..Default::default() });
        let doc = Document::new(275., 275.);
        let mut panel = Panel::showing(app, move |app, ui| {
            if let Some(studio) = app.ui.font_studio.as_mut() {
                coverage_ui(ui, studio, &doc, &FrameGlyphMapping::new(), crate::i18n::Lang::EN);
            }
        });
        panel.click("Glyph coverage");
        panel.take_said();
        panel.click("Save as character set");
        panel.frame();
        assert_eq!(panel.take_said(), ["Character set saved."]);
        assert!(!panel.is_live("Character set saved."), "the notice is not a second live region");
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.character_set_name = "Two".into();
        }
        panel.frame();
        assert!(panel.shows("Character set saved."), "the first notice still shows");
        panel.take_said();
        panel.click("Save as character set");
        panel.frame();
        assert_eq!(panel.take_said(), ["Character set saved."], "the second save is announced");
        assert!(panel.statuses().iter().any(|status| status.contains("Character set saved.")), "the status node carries the second save");
        panel.click("Remove character set");
        panel.frame();
        assert_eq!(panel.take_said(), ["Character set removed."]);
    }

    /// Assign glyph artboards renames the artboards the Artboard tool selected, in document order, in one undo step,
    /// and says when fitted advances are checked with saved values that differ from the panel's.
    #[test]
    fn assign_glyph_artboards_renames_the_artboard_tool_selection() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[Rect::new(300., 0., 575., 275.)]);
        app.run("document.setFontSettings", serde_json::json!({"family": "Assign", "autoSpace": true}))?;
        app.run("type.createFont", serde_json::json!({}))?;
        app.select_tool("artboard");
        app.session.set_tool_option("selected", &serde_json::json!([1, 0]));
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.));
        panel.click("Assign glyph artboards");
        panel.advance(1.);
        panel.frame();
        assert!(!panel.enabled("Assign characters"), "no characters entered");
        let notice = "Assigning checks fitted advances with the saved margin and baseline. Save Settings to check with the values shown.";
        assert!(!panel.shows(notice));
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.assign_characters = "XY".into();
            studio.margin = 100;
        }
        panel.frame();
        assert!(panel.shows(notice), "the panel's margin differs from the saved one");
        panel.click("Assign characters");
        panel.frame();
        let names = |panel: &Panel| -> Vec<String> {
            panel.app().session.active().map(|state| state.doc.artboards.iter().map(|board| board.name.clone()).collect()).unwrap_or_default()
        };
        assert_eq!(names(&panel), ["U+0058", "U+0059"]);
        panel.app().run("edit.undo", serde_json::json!({}))?;
        assert_eq!(names(&panel), ["A", "Reference 1"]);
        Ok(())
    }

    /// An assignment whose result has the same text as the notice already shown is announced again.
    #[test]
    fn every_glyph_assignment_is_announced() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[Rect::new(300., 0., 575., 275.)]);
        app.run("type.createFont", serde_json::json!({}))?;
        app.select_tool("artboard");
        app.session.set_tool_option("selected", &serde_json::json!([1, 0]));
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.));
        panel.click("Assign glyph artboards");
        panel.advance(1.);
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.assign_characters = "XY".into();
        }
        panel.frame();
        panel.take_said();
        panel.click("Assign characters");
        panel.frame();
        assert_eq!(panel.take_said(), ["Glyph artboards renamed 2"]);
        assert!(!panel.is_live("Glyph artboards renamed 2"), "the notice is not a second live region");
        panel.click("Assign characters");
        panel.frame();
        assert_eq!(panel.take_said(), ["Glyph artboards renamed 0"]);
        panel.click("Assign characters");
        panel.frame();
        assert!(panel.shows("Glyph artboards renamed 0"), "the notice keeps its text");
        assert_eq!(panel.take_said(), ["Glyph artboards renamed 0"], "the repeated assignment is announced");
        Ok(())
    }

    /// Without saved settings, the assignment says it checks fitted advances with the default margin and baseline.
    #[test]
    fn assign_glyph_artboards_names_the_default_margin_without_saved_settings() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[]);
        app.run("type.createFont", serde_json::json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.));
        panel.click("Assign glyph artboards");
        let notice = "Assigning checks fitted advances with the default margin of 50 and baseline of 800 until settings are saved.";
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.auto_space = true;
        }
        panel.frame();
        assert!(!panel.shows(notice), "the panel shows the default margin");
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.margin = 100;
        }
        panel.frame();
        assert!(panel.shows(notice));
        Ok(())
    }

    #[test]
    fn add_all_missing_glyph_artboards_is_one_undo_step() -> Result<(), String> {
        let mut app = app_with_artboards(&[]);
        assert_eq!(add_glyph_artboards(&mut app, "ABC", false)?, Some(1));
        let state = app.session.active().ok_or("Missing drawing")?;
        let names: Vec<_> = state.doc.artboards.iter().map(|board| board.name.clone()).collect();
        assert_eq!(names, ["A", "U+0042", "U+0043"]);
        let revision = state.revision;
        assert_eq!(add_glyph_artboards(&mut app, "AB", false)?, None);
        assert_eq!(app.session.active().ok_or("Missing drawing")?.revision, revision);
        app.run("edit.undo", serde_json::json!({}))?;
        assert_eq!(app.session.active().ok_or("Missing drawing")?.doc.artboards.len(), 1);
        Ok(())
    }

    #[test]
    fn glyph_coverage_focus_follows_the_character_when_mappings_change() -> Result<(), String> {
        use egui_kittest::{Harness, kittest::Queryable};

        let mut app = app_with_artboards(&[]);
        let d = add_glyph_artboard(&mut app, 'D', false)?;
        let mut studio = Studio { coverage: "ABCD".into(), ..Default::default() };
        let action = std::cell::Cell::new((None, None));
        let mut harness = Harness::builder().build_ui_state(
            |ui, app: &mut VectorcraftApp| {
                let doc = &app.session.active().unwrap().doc;
                let next = coverage_ui(ui, &mut studio, doc, &FrameGlyphMapping::new(), crate::i18n::Lang::EN);
                if next != (None, None) {
                    action.set(next);
                }
            },
            app,
        );
        harness.get_by_label("Glyph coverage").click();
        harness.run();

        let add_b = "B  U+0042 Add glyph artboard";
        harness.get_by_label(add_b).focus();
        harness.run();
        assert!(harness.get_by_label(add_b).is_focused());
        add_glyph_artboard(harness.state_mut(), 'B', false)?;
        harness.run();
        let c_inherited_focus = harness.get_by_label("C  U+0043 Add glyph artboard").is_focused();
        harness.key_press(egui::Key::Enter);
        harness.run();
        let after_addition = action.take();

        let go_to_d = "D  U+0044 Go to glyph artboard";
        harness.get_by_label(go_to_d).focus();
        harness.run();
        assert!(harness.get_by_label(go_to_d).is_focused());
        add_glyph_artboard(harness.state_mut(), 'C', false)?;
        harness.run();
        let d_kept_focus = harness.get_by_label(go_to_d).is_focused();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(!c_inherited_focus, "C inherited focus from the removed Add B button");
        assert_eq!(after_addition, (None, None));
        assert!(d_kept_focus, "Go to D lost focus when C entered the list before it");
        assert_eq!(action.get(), (Some(d), None));
        Ok(())
    }

    #[test]
    fn glyph_coverage_wraps_whole_buttons() {
        let context = egui::Context::default();
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            for (action, enabled) in [("Go to glyph artboard", true), ("Add glyph artboard", false)] {
                ui.push_id(action, |ui| {
                    let (first, second) =
                        ui.horizontal_wrapped(|ui| (glyph_button(ui, 'A', action, enabled).rect, glyph_button(ui, 'B', action, enabled).rect)).inner;
                    let narrow_width = first.width() + ui.spacing().item_spacing.x + second.width() * 0.65;
                    ui.push_id("narrow", |ui| {
                        ui.set_max_width(narrow_width);
                        ui.horizontal_wrapped(|ui| {
                            let first = glyph_button(ui, 'A', action, enabled).rect;
                            let wrapped = glyph_button(ui, 'B', action, enabled).rect;
                            assert!(wrapped.top() >= first.bottom(), "{action}: the second button should start a new row");
                            assert!(wrapped.width() >= second.width() - 1.0, "{action}: the button should keep its full width");
                            assert!(wrapped.height() <= second.height() + 1.0, "{action}: the label should stay on one line");
                        });
                    });
                });
            }
        });
        output.drop_without_applying_deltas();
    }

    #[test]
    fn glyph_coverage_disables_addition_at_the_mapped_limit() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let mut doc = Document::new(275., 275.);
        let template = doc.artboards[0].clone();
        let limit = 65_000;
        for (i, ch) in ('A'..).filter(|ch| !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}')).take(limit).enumerate()
        {
            let mut board = template.clone();
            board.id = (i + 2) as u32;
            board.name = format!("U+{:04X}", u32::from(ch));
            doc.artboards.push(board);
        }
        let last = doc.artboards.pop().unwrap();
        for at_limit in [false, true] {
            if at_limit {
                doc.artboards.push(last.clone());
            }
            let mut studio = Studio { coverage: "!".into(), coverage_filter: "A".into(), ..Default::default() };
            let mut harness = Harness::builder().build_ui(|ui| {
                coverage_ui(ui, &mut studio, &doc, &FrameGlyphMapping::new(), crate::i18n::Lang::EN);
            });
            harness.get_by_label("Glyph coverage").click();
            harness.run();
            let add = harness.get_by_label("!  U+0021 Add glyph artboard");
            assert_eq!(add.accesskit_node().is_disabled(), at_limit);
            assert!(!harness.get_by_label("A  U+0041 Go to glyph artboard").accesskit_node().is_disabled());
            if at_limit {
                harness.get_by_label("The font already has the maximum number of mapped glyphs.");
            }
        }
    }

    fn place_glyph_in_copy(doc: &Document) -> Result<Artboard, String> {
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc.clone(), None);
        session.execute("document.addGlyphArtboard", &serde_json::json!({"character": "B"})).map_err(|error| error.to_string())?;
        Ok(session.doc().map_err(|error| error.to_string())?.doc.artboards[doc.artboards.len()].clone())
    }

    #[test]
    fn missing_glyph_artboard_avoids_existing_pasteboard_artwork() -> Result<(), String> {
        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let artwork = Rect::new(150., 30., 190., 70.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        let board = place_glyph_in_copy(&doc)?;
        assert_eq!(board.name, "U+0042");
        let placed = board.rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
        Ok(())
    }

    #[test]
    fn the_first_glyph_artboard_avoids_existing_pasteboard_artwork() -> Result<(), String> {
        let mut doc = Document::new(100., 100.);
        doc.artboards.clear();
        let no_artwork = place_glyph_in_copy(&doc)?;
        assert_eq!(no_artwork.name, "U+0042");
        assert_eq!(no_artwork.rect, Rect::new(632., 0., 1244., 792.));
        let artwork = Rect::new(700., 50., 730., 80.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).map_err(|error| error.to_string())?;
        let board = place_glyph_in_copy(&doc)?;
        assert_eq!(board.name, "U+0042");
        let placed = board.rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
        Ok(())
    }

    #[test]
    fn adding_a_glyph_artboard_uses_placement_after_held_tool_input() {
        use serde_json::json;
        use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 800, "height": 200, "name": "Glyphs"})).unwrap();
        let mut merge_shapes = Vec::new();
        for k in 0..40 {
            let shape = app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
            merge_shapes.push(shape["id"].clone());
        }
        let artwork = app.run("shape.rectangle", json!({"x": 700, "y": 50, "width": 30, "height": 30})).unwrap();
        let id = vectorcraft_doc::NodeId(artwork["id"].as_u64().unwrap());
        app.run("select.set", json!({"ids": merge_shapes})).unwrap();
        app.select_tool("shapeBuilder");
        let view = app.view_info();
        app.session.pointer(&PointerEvent::new(PointerKind::Move, 15., 10.), view).unwrap();
        app.session.tool_poll(view, true).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, 15., 10.), view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 15., 10.), view).unwrap();
        assert!(app.session.tool_waiting(), "the merge is pending before Add computes placement");
        let cmd = Mods { cmd: true, ..Default::default() };
        let before_drag = app.session.input_count();
        for (kind, x) in [(PointerKind::Down, 715.), (PointerKind::Drag, 895.), (PointerKind::Up, 895.)] {
            app.session.pointer(&PointerEvent::new(kind, x, 65.).with_mods(cmd), view).unwrap();
        }
        assert!(!app.session.input_applied(before_drag, app.session.input_count()), "the drag is still held");
        let initial = app.session.active().unwrap();
        let old_placement = place_glyph_in_copy(&initial.doc).unwrap().rect;

        add_glyph_artboard(&mut app, 'B', false).unwrap();
        let state = app.session.active().unwrap();
        let moved = state.doc.node(id).unwrap().geometric_bounds().unwrap();
        let board = state.doc.artboards.iter().find(|board| board.name == "U+0042").unwrap();
        assert!(old_placement.intersect(moved).area() > 0., "the held drag blocks the original location");
        assert!(board.rect.intersect(moved).area() <= 0., "the new board avoids the moved artwork");
    }

    #[test]
    fn adding_glyph_artboards_uses_the_kept_typing_bounds() {
        use serde_json::json;
        use vectorcraft_doc::NodeId;

        for first in [true, false] {
            let mut doc = Document::new(100., 100.);
            if first {
                doc.artboards.clear();
            } else {
                doc.artboards[0].name = "A".into();
            }
            let board_count = doc.artboards.len();
            let empty_placement = place_glyph_in_copy(&doc).unwrap().rect;
            let text_x = empty_placement.x0 - 40.;
            let mut session = vectorcraft_engine::Session::new();
            session.add_document(doc, None);
            let mut app = VectorcraftApp::new(session, Default::default());
            app.run("prefs.set", json!({"key":"realTimeDrawing","value":false})).unwrap();
            let value = app.run("text.create", json!({"x":text_x,"y":50,"text":"I","font":"Source Sans 3"})).unwrap();
            let id = NodeId(value["id"].as_u64().unwrap());
            app.run("select.set", json!({"ids":[id.0]})).unwrap();
            app.select_tool("type");
            app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
            app.session.set_tool_option("select", &json!({"start":1,"end":1}));
            let mut app = crate::testing::windowed(app);
            let ctx = app.ui_ctx.clone().unwrap();
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);

            let artwork = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
            let short = artwork(&app);
            let old_placement = place_glyph_in_copy(&app.session.active().unwrap().doc).unwrap().rect;
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("W".repeat(48))]);
            assert_eq!(app.session.tool_options()["typing"], json!(true));
            assert!(artwork(&app).width() > short.width(), "the type grows as it is typed");

            add_glyph_artboard(&mut app, 'B', false).unwrap();
            let grown = artwork(&app);
            let board = &app.session.active().unwrap().doc.artboards[board_count];
            assert_eq!(board.name, "U+0042");
            assert!(old_placement.intersect(grown).area() > 0., "the kept type blocks the original location");
            assert!(board.rect.intersect(grown).area() <= 0., "first glyph artboard {first}: {:?} overlaps {grown:?}", board.rect);

            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().doc.artboards.len(), board_count);
            assert_eq!(artwork(&app), grown, "undoing the artboard keeps the preceding typing");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(artwork(&app), short, "the typing is its own undo step");
        }
    }

    fn metrics_document(width: f64) -> Result<Document, String> {
        let mut doc = Document::new(width, 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 50., 260., 420.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        Ok(doc)
    }

    fn linked_metrics_document() -> Result<Document, String> {
        let mut doc = metrics_document(600.)?;
        let mut other = doc.artboards[0].clone();
        other.id += 1;
        other.name = "B".into();
        other.rect = Rect::new(650., 0., 1250., 1000.);
        doc.artboards.push(other);
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(680., 50., 880., 420.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
        Ok(doc)
    }

    #[test]
    fn linked_metrics_update_explicitly_and_survive_saved_settings() -> Result<(), String> {
        let doc = linked_metrics_document()?;
        let mut studio = Studio {
            family: "Linked Proof".into(),
            metric_character: "B".into(),
            metric_link_source: "A".into(),
            metric_link_offset: 20,
            ..Default::default()
        };
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc.clone(), None);
        let revision = session.active().ok_or("Missing drawing")?.revision;
        studio.set_metric_link(&mut session)?;
        assert_eq!(studio.features.glyph_metrics[&'B'], GlyphMetrics { advance: 620, left_bearing: 30 });
        studio.metric_character = "A".into();
        studio.set_custom_metrics(&doc)?;
        studio.features.glyph_metrics.get_mut(&'A').ok_or("Missing A")?.advance = 700;
        assert_eq!(studio.features.glyph_metrics[&'B'].advance, 620);
        let result =
            session.execute("document.updateLinkedFontMetrics", &studio.metric_link_params(&studio.features)).map_err(|error| error.to_string())?;
        let updated: Features = serde_json::from_value(result["features"].clone()).map_err(|error| error.to_string())?;
        assert_eq!(updated.glyph_metrics[&'B'].advance, 720);
        assert_eq!(session.active().ok_or("Missing drawing")?.revision, revision);
        assert!(session.active().ok_or("Missing drawing")?.doc.unknown.get(KEY).is_none());
        studio.update_metric_links(&mut session, studio.features.clone())?;
        assert_eq!(studio.features.glyph_metrics[&'B'], GlyphMetrics { advance: 720, left_bearing: 30 });
        let before = studio.features.clone();
        studio.metric_link_source = "B".into();
        assert!(studio.set_metric_link(&mut session).is_err());
        assert_eq!(studio.features, before, "cyclic link cannot change saved rules or metrics");
        studio.store(&mut session)?;
        let saved = session.active().and_then(|state| state.doc.unknown.get(KEY)).ok_or("Missing settings")?;
        let reopened: Studio = serde_json::from_value(saved.clone()).map_err(|error| error.to_string())?;
        assert_eq!(reopened.features.glyph_metric_links, before.glyph_metric_links);
        assert_eq!(reopened.features.glyph_metrics, before.glyph_metrics);
        Ok(())
    }

    #[test]
    fn linked_metric_controls_apply_updates_in_the_font_studio_panel() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(linked_metrics_document()?, None);
        let uid = session.active().map(|state| state.uid);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Linked Proof".into(), ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Linked glyph metrics");
        panel.frame();
        panel.set_text("Target character", "B");
        panel.set_text("Source character", "A");
        panel.click("Set metric link");
        panel.frame();
        let studio = panel.app().ui.font_studio.as_ref().ok_or("Missing Font Studio")?.clone();
        assert_eq!(studio.features.glyph_metrics[&'B'], GlyphMetrics { advance: 600, left_bearing: 30 });
        assert_eq!(studio.features.glyph_metric_links.len(), 1);
        panel.click("Update linked metrics");
        panel.frame();
        panel.click("Save Settings");
        panel.frame();
        let saved = panel.app().session.active().and_then(|state| state.doc.unknown.get(KEY)).cloned().ok_or("Missing saved settings")?;
        let reopened: Studio = serde_json::from_value(saved).map_err(|error| error.to_string())?;
        assert_eq!(reopened.features.glyph_metrics[&'B'].advance, 600);
        assert_eq!(reopened.features.glyph_metric_links, studio.features.glyph_metric_links);
        Ok(())
    }
    #[test]
    fn removing_a_link_with_the_keyboard_restores_focus_to_the_target_character() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(linked_metrics_document()?, None);
        let uid = session.active().map(|state| state.uid);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Linked Proof".into(), ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Linked glyph metrics");
        panel.frame();
        panel.set_text("Target character", "B");
        panel.set_text("Source character", "A");
        panel.click("Set metric link");
        panel.frame();
        let remove = "Remove link B Advance = A Advance";
        panel.focus(remove);
        assert!(panel.focused(remove), "the link button has keyboard focus");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        let studio = panel.app().ui.font_studio.as_ref().ok_or("Missing Font Studio")?.clone();
        assert!(studio.features.glyph_metric_links.is_empty(), "the link is removed");
        assert_eq!(studio.features.glyph_metrics[&'B'], GlyphMetrics { advance: 600, left_bearing: 30 }, "the numeric metrics are retained");
        assert!(panel.focused("Target character"), "keyboard focus returns to the existing editor");
        Ok(())
    }

    #[test]
    fn linked_metric_remove_buttons_have_distinct_accessible_names() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(linked_metrics_document()?, None);
        let uid = session.active().map(|state| state.uid);
        let mut app = VectorcraftApp::new(session, Default::default());
        let mut studio = Studio { open: true, uid, family: "Linked Proof".into(), ..Default::default() };
        studio.features.glyph_metrics.insert('B', GlyphMetrics { advance: 600, left_bearing: 30 });
        let links = studio.features.glyph_metric_links.entry('B').or_default();
        links.advance = Some(MetricLink::new("A", Metric::Advance));
        links.left = Some(MetricLink::new("A", Metric::Left));
        app.ui.font_studio = Some(studio);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Linked glyph metrics");
        panel.frame();
        let advance = "Remove link B Advance = A Advance";
        let left = "Remove link B Left bearing = A Left bearing";
        let names = panel.read_out();
        assert!(names.iter().any(|name| name.ends_with(advance)), "the advance removal is named by its link");
        assert!(names.iter().any(|name| name.ends_with(left)), "the left bearing removal is named by its link");
        panel.focus(advance);
        for _ in 0..30 {
            panel.advance(0.1);
            panel.frame();
        }
        assert!(panel.focused(advance), "the named removal can receive keyboard focus");
        assert!(focused_shows_whole(&panel), "the named removal is fully visible before clicking");
        panel.click(advance);
        panel.frame();
        let studio = panel.app().ui.font_studio.as_ref().ok_or("Missing Font Studio")?.clone();
        let links = &studio.features.glyph_metric_links[&'B'];
        assert!(links.advance.is_none(), "the identified link is removed");
        assert_eq!(links.left, Some(MetricLink::new("A", Metric::Left)), "the other link remains");
        assert_eq!(studio.features.glyph_metrics[&'B'], GlyphMetrics { advance: 600, left_bearing: 30 });
        Ok(())
    }

    #[test]
    fn custom_metrics_can_replace_an_out_of_range_default_advance() -> Result<(), String> {
        let doc = metrics_document(16_001.)?;
        let mut studio = Studio { family: "Metric Proof".into(), metric_character: "A".into(), ..Default::default() };
        studio.set_custom_metrics(&doc)?;
        assert_eq!(studio.features.glyph_metrics[&'A'], GlyphMetrics { advance: 16_000, left_bearing: 20 });
        studio.features.glyph_metrics.get_mut(&'A').ok_or("Missing A")?.advance = 600;
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        studio.store(&mut session)?;
        Ok(())
    }

    #[test]
    fn custom_metrics_only_collect_the_target_and_its_bearing_master() -> Result<(), String> {
        let mut doc = metrics_document(600.)?;
        let layer = doc.layers[0].id;
        let mut other = doc.artboards[0].clone();
        other.id += 1;
        other.name = "B".into();
        other.rect = Rect::new(650., 0., 1250., 1000.);
        doc.artboards.push(other);
        let mut open = craft_geom::BezPath::new();
        open.move_to((700., 50.));
        open.line_to((820., 50.));
        open.line_to((820., 330.));
        let node = Node::path(doc.alloc_id(), craft_geom::PathData::from_bezpath(&open), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;

        let mut studio = Studio { metric_character: "A".into(), ..Default::default() };
        studio.set_custom_metrics(&doc)?;
        assert_eq!(studio.features.glyph_metrics[&'A'].advance, 600);
        studio.features.glyph_metrics.clear();

        studio.features.weight_masters = "A=B".into();
        let error = studio.set_custom_metrics(&doc).expect_err("The glyph needs a closed outline");
        assert!(error.contains("Close all paths"), "{error}");
        studio.metric_character = "B".into();
        let error = studio.set_custom_metrics(&doc).expect_err("The glyph needs a closed outline");
        assert!(error.contains("Close all paths"), "{error}");
        Ok(())
    }

    #[test]
    fn selecting_existing_custom_metrics_preserves_both_edited_values() -> Result<(), String> {
        let doc = metrics_document(600.)?;
        let mut studio = Studio { metric_character: "A".into(), ..Default::default() };
        studio.set_custom_metrics(&doc)?;
        assert_eq!(studio.features.glyph_metrics[&'A'], GlyphMetrics { advance: 600, left_bearing: 20 });
        let custom = GlyphMetrics { advance: 480, left_bearing: -20 };
        studio.features.glyph_metrics.insert('A', custom);
        studio.metric_character = "Z".into();
        assert_eq!(studio.set_custom_metrics(&doc).err().as_deref(), Some("Enter one mapped character."));
        studio.metric_character = "A".into();
        assert_eq!(studio.set_custom_metrics(&doc).err().as_deref(), Some("Metrics already set for this character. Edit or reset them below."));
        assert_eq!(studio.features.glyph_metrics[&'A'], custom);
        Ok(())
    }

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
    /// The OpenType features section edits the ligature caret list.
    #[test]
    fn the_ligature_caret_field_edits_the_caret_list() {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 300, "height": 500, "name": "Carets"})).unwrap();
        let uid = app.session.active().map(|st| st.uid);
        let features = Features { ligatures: "fi=ﬁ".into(), ligature_carets: "ﬁ=100".into(), ..Default::default() };
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), features, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("OpenType features");
        panel.advance(1.);
        panel.frame();
        assert!(panel.texts().iter().any(|(text, _)| text == "Ligature carets in font units (ﬃ=200+400)"), "the section labels the field");
        let field = panel.rect_role_with_value(craft::ui::contract::Role::TEXT_INPUT, "ﬁ=100");
        panel.click_at(field.center());
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("ﬁ=150");
        panel.frame();
        let carets = panel.app().ui.font_studio.as_ref().map(|s| s.features.ligature_carets.clone());
        assert_eq!(carets.as_deref(), Some("ﬁ=150"), "the field sets the caret list");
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

    #[test]
    fn outline_import_announces_picker_and_command_failures_with_status_hidden() {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::host::ScriptedFiles;
        use craft::ui::contract::Role;
        use serde_json::json;
        use std::sync::Arc;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.status_bar = false;
        app.services.read = Some(Box::new(|_| Err("Test font path could not be read.".into())));
        let picker = Arc::new(ScriptedFiles::held().in_browser());
        picks::install_window_files(&mut app, Arc::clone(&picker));
        app.run("type.createFont", json!({})).unwrap();
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.type_into("Characters to import", "A");
        let choose = "Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC";
        panel.focus(choose);
        for picked in [
            Picked::Failed("Test font read failed.".into()),
            Picked::Contents(vec![("invalid.ttf".into(), b"invalid".to_vec())]),
            Picked::Paths(vec!["unreadable.ttf".into()]),
            Picked::Unavailable("Test picker unavailable.".into()),
        ] {
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            picker.answer(picked);
            file_asks::poll(&mut panel.app());
            panel.frame();
            let message = panel.app().ui.status.replacen('\n', " ", 1);
            assert!(!message.is_empty());
            assert!(panel.shows_assertive_alert(&message), "{message}");
            assert!(panel.focused(choose));
            assert!(panel.app().session.documents().is_empty());
        }
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        picker.answer(Picked::Cancelled);
        let previous = panel.app().ui.status.clone();
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert_eq!(panel.app().ui.status, previous);
        assert!(!panel.shows_role(&previous, Role::ALERT));
    }

    /// A file service that records the read limit of each pick and leaves the answers to a [`ScriptedFiles`].
    pub(crate) struct ReadLimits {
        files: std::sync::Arc<craft::host::ScriptedFiles>,
        limits: std::sync::Mutex<Vec<Option<usize>>>,
    }

    impl ReadLimits {
        pub(crate) fn new(files: std::sync::Arc<craft::host::ScriptedFiles>) -> Self {
            Self { files, limits: Default::default() }
        }

        pub(crate) fn limits(&self) -> Vec<Option<usize>> {
            self.limits.lock().map(|limits| limits.clone()).unwrap_or_default()
        }

        fn record(&self, limit: Option<usize>) {
            if let Ok(mut limits) = self.limits.lock() {
                limits.push(limit);
            }
        }
    }

    impl craft::host::Files for ReadLimits {
        fn pick(&self, request: PickRequest) -> craft::host::PickId {
            self.record(None);
            self.files.pick(request)
        }
        fn pick_with_read_limit(&self, request: PickRequest, limit: usize) -> craft::host::PickId {
            self.record(Some(limit));
            self.files.pick(request)
        }
        fn take_answer(&self, id: craft::host::PickId) -> Option<Picked> {
            self.files.take_answer(id)
        }
        fn forget(&self, id: craft::host::PickId) {
            self.files.forget(id);
        }
        fn pending_pick(&self) -> Option<craft::host::PendingPick> {
            self.files.pending_pick()
        }
        fn read(&self, path: &std::path::Path) -> Result<Vec<u8>, craft::host::FileError> {
            self.files.read(path)
        }
        fn write(&self, path: &std::path::Path, bytes: &[u8], intent: craft::host::WriteIntent) -> Result<bool, craft::host::FileError> {
            self.files.write(path, bytes, intent)
        }
        fn last_folder(&self, purpose: &str) -> Option<std::path::PathBuf> {
            self.files.last_folder(purpose)
        }
        fn save(&self, request: PickRequest, bytes: Vec<u8>) -> craft::host::PickId {
            self.files.save(request, bytes)
        }
        fn can_pick(&self) -> bool {
            self.files.can_pick()
        }
        fn browser_saves(&self) -> bool {
            self.files.browser_saves()
        }
    }

    #[test]
    fn outline_import_asks_the_picker_to_refuse_a_font_over_32_mib_before_reading_it() {
        use crate::tests::panel_harness::Panel;
        use craft::host::ScriptedFiles;
        use serde_json::json;
        use std::sync::Arc;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = Arc::new(ScriptedFiles::held().in_browser());
        let files = Arc::new(ReadLimits::new(Arc::clone(&picker)));
        let ctx = app.ui_ctx.get_or_insert_with(crate::testing::ui_context).clone();
        app.host.with_files(files.clone()).install(&ctx);
        app.run("type.createFont", json!({})).unwrap();
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.type_into("Characters to import", "A");
        let limit = vectorcraft_engine::font_export::MAX_FONT_IMPORT_BYTES;

        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        assert_eq!(files.limits(), [Some(limit)]);
        picker.answer(Picked::Failed(format!("Choose a file no larger than {limit} bytes. large.ttf exceeds this limit.")));
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert_eq!(panel.app().ui.font_import_error.as_deref(), Some("Choose a font file of at most 32 MiB."));
        assert!(panel.app().session.documents().is_empty());

        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        assert_eq!(files.limits(), [Some(limit), Some(limit)]);
        picker.answer(Picked::Cancelled);
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert!(panel.app().session.documents().is_empty());
    }

    #[test]
    fn outline_import_works_from_an_empty_session_and_outlives_the_active_drawing() {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut glyph = Document::new(300., 500.);
        glyph.artboards[0].name = "A".into();
        let layer = glyph.layers[0].id;
        let path = shapes::rectangle(Rect::new(20., 50., 260., 420.));
        let node = Node::path(glyph.alloc_id(), path, Appearance::default_art());
        glyph.insert(Some(layer), 0, node).unwrap();
        let font = export(&collect(&glyph, "", 800).unwrap(), "Outline Import Test", "", "ttf").unwrap();

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = picks::scripted_browser(&mut app);
        app.run("type.createFont", json!({})).unwrap();
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        assert!(!panel.shows("Save Settings"));
        assert!(panel.shows_role("Characters to import", Role::TEXT_INPUT));
        panel.focus("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        assert!(panel.focused("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC"));
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(picker.requests().is_empty());
        assert!(panel.shows_role("Enter 1 to 256 characters to import.", Role::ALERT));

        panel.type_into("Characters to import", "A");
        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        assert_eq!(picker.requests()[0].filters[0].extensions, ["ttf", "otf", "woff", "woff2", "ttc", "otc"]);
        picker.cancel();
        file_asks::poll(&mut panel.app());
        assert!(panel.app().session.documents().is_empty());
        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        picker.fail("Test font read failed.");
        file_asks::poll(&mut panel.app());
        assert!(panel.app().ui.status.contains("Test font read failed."));
        assert!(panel.app().session.documents().is_empty());

        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        picker.answer_contents(&[("proof.ttf", &font)]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc.artboards[0].name, "U+0041");
        assert!(panel.texts().iter().any(|(text, _)| text == "Family"));

        panel.click("Import font outlines");
        panel.advance(1.);
        panel.type_into("Characters to import", "A");
        panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
        assert!(panel.app().session.close_document(0));
        panel.frame();
        assert!(panel.shows("Import font outlines"));
        assert!(!panel.texts().iter().any(|(text, _)| text == "Family"));
        picker.answer_contents(&[("proof.ttf", &font)]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc.artboards[0].name, "U+0041");
    }

    #[test]
    fn collection_import_waits_for_a_face_choice_and_can_be_cancelled() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = picks::scripted_browser(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.type_into("Characters to import", "A");
        let choose = "Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC";
        for cancel in [true, false] {
            panel.click(choose);
            picker.answer_contents(&[("Poster.ttc", &data)]);
            file_asks::poll(&mut panel.app());
            panel.frame();
            assert!(panel.app().session.documents().is_empty());
            assert!(!panel.enabled("Import selected face"));
            let app = panel.app();
            let pending = app.ui.font_import_collection.as_ref().ok_or("Missing face picker")?;
            assert_eq!(
                pending.faces.iter().map(|face| (face.index, face.style.as_deref())).collect::<Vec<_>>(),
                [(0, Some("Regular")), (1, Some("Bold"))]
            );
            drop(app);
            if cancel {
                panel.click("Cancel");
                assert!(panel.app().ui.font_import_collection.is_none());
                assert!(panel.app().session.documents().is_empty());
            } else {
                panel.click_role("Font collection face", Role::COMBO_BOX);
                panel.click("Poster — Bold (2, ttf)");
                panel.frame();
                assert_eq!(panel.app().ui.font_import_collection.as_ref().and_then(|pending| pending.selected), Some(1));
                assert!(panel.enabled("Import selected face"));
                panel.click("Import selected face");
                assert!(panel.app().ui.font_import_collection.is_none());
                assert_eq!(panel.app().session.documents().len(), 1);
                assert_eq!(panel.app().session.active().ok_or("Missing imported drawing")?.doc.artboards[0].name, "U+0041");
            }
        }
        Ok(())
    }

    fn coverage_fixture(characters: &str) -> Result<Vec<u8>, String> {
        let mut doc = Document::new(300., 500.);
        let layer = doc.layers[0].id;
        let template = doc.artboards[0].clone();
        for (i, ch) in characters.chars().enumerate() {
            let x = i as f64 * 350.;
            let mut board = template.clone();
            board.id = (i + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 300., 500.);
            if i == 0 {
                doc.artboards[0] = board;
            } else {
                doc.artboards.push(board);
            }
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x + 20., 50., x + 260., 420.)), Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|error| error.to_string())?;
        }
        export(&collect(&doc, "", 800)?, "Browse Test", "", "ttf")
    }

    #[test]
    fn browsing_font_characters_creates_only_the_chosen_outline_artboards() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        let font = coverage_fixture("AB")?;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = picks::scripted_browser(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.click("Browse font characters");
        picker.answer_contents(&[("Browse.ttf", &font)]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert!(panel.app().session.documents().is_empty());
        assert!(!panel.enabled("Import selected characters"));
        panel.type_into("Find character or U+ code point", "U+0042");
        panel.frame();
        assert!(!panel.shows("U+0041  A"));
        panel.click_role("U+0042  B", Role::CHECK_BOX);
        assert!(panel.enabled("Import selected characters"));
        panel.click_role("Find character or U+ code point", Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.key(egui::Key::Backspace, egui::Modifiers::NONE);
        panel.frame();
        panel.click_role("U+0041  A", Role::CHECK_BOX);
        assert_eq!(panel.app().ui.font_import_coverage.as_ref().ok_or("Missing font browser")?.chosen, ['B', 'A']);
        assert!(panel.app().session.documents().is_empty());
        panel.click("Import selected characters");
        assert!(panel.app().ui.font_import_coverage.is_none());
        let app = panel.app();
        let doc = &app.session.active().ok_or("Missing imported drawing")?.doc;
        assert_eq!(doc.artboards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["U+0042", "U+0041"]);
        Ok(())
    }

    #[test]
    fn browsing_a_font_collection_requires_a_face_and_cancel_creates_no_drawing() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = picks::scripted_browser(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        for cancel in [true, false] {
            panel.click("Browse font characters");
            picker.answer_contents(&[("Poster.ttc", &data)]);
            file_asks::poll(&mut panel.app());
            panel.frame();
            assert!(!panel.enabled("Import selected characters"));
            assert!(panel.app().session.documents().is_empty());
            panel.click_role("Font collection face", Role::COMBO_BOX);
            panel.click("Poster — Bold (2, ttf)");
            panel.frame();
            assert_eq!(panel.app().ui.font_import_coverage.as_ref().and_then(|pending| pending.face), Some(1));
            panel.click_role("U+0041  A", Role::CHECK_BOX);
            if cancel {
                panel.click("Cancel");
                assert!(panel.app().session.documents().is_empty());
            } else {
                panel.click("Import selected characters");
                assert_eq!(panel.app().session.active().ok_or("Missing imported face")?.doc.artboards[0].name, "U+0041");
            }
            assert!(panel.app().ui.font_import_coverage.is_none());
        }
        Ok(())
    }

    #[test]
    fn browsing_a_native_standalone_font_asks_again_before_importing_the_selected_characters() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        let font = coverage_fixture("A")?;
        let folder = crate::tests_folder::Folder::new("font-browse-standalone");
        let path = folder.join("Browse.ttf");
        std::fs::write(&path, font).map_err(|error| error.to_string())?;
        let path = path.to_str().ok_or("Expected a Unicode test path")?;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|error| error.to_string())));
        let picker = picks::scripted(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.click("Browse font characters");
        picker.answer(&[path]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        panel.click_role("U+0041  A", Role::CHECK_BOX);
        panel.click("Choose font for import");
        assert_eq!(picker.requests().len(), 2);
        assert!(panel.app().session.documents().is_empty());
        assert_eq!(panel.value_role("Characters to import", Role::TEXT_INPUT).as_deref(), Some("A"));
        picker.answer(&[path]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        let app = panel.app();
        let imported = app.session.active().ok_or("Missing imported font")?;
        assert_eq!(imported.doc.artboards[0].name, "U+0041");
        assert_eq!(imported.imported_from.as_deref(), Some(path));
        Ok(())
    }

    #[test]
    fn browsing_a_native_collection_uses_the_existing_verified_face_import() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::ui::contract::Role;
        use serde_json::json;

        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;
        let folder = crate::tests_folder::Folder::new("font-browse-collection");
        let path = folder.join("Poster.ttc");
        std::fs::write(&path, &data).map_err(|error| error.to_string())?;
        let path = path.to_str().ok_or("Expected a Unicode test path")?;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|error| error.to_string())));
        let picker = picks::scripted(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.click("Browse font characters");
        picker.answer(&[path]);
        file_asks::poll(&mut panel.app());
        panel.frame();
        panel.click_role("Font collection face", Role::COMBO_BOX);
        panel.click("Poster — Bold (2, ttf)");
        panel.frame();
        panel.click_role("U+0041  A", Role::CHECK_BOX);
        std::fs::write(path, b"changed").map_err(|error| error.to_string())?;
        panel.click("Import selected characters");
        assert!(panel.app().session.documents().is_empty());
        assert!(
            panel
                .app()
                .ui
                .font_import_coverage
                .as_ref()
                .and_then(|pending| pending.error.as_deref())
                .is_some_and(|error| error.contains("collection changed"))
        );
        std::fs::write(path, data).map_err(|error| error.to_string())?;
        panel.click("Import selected characters");
        let app = panel.app();
        let imported = app.session.active().ok_or("Missing imported font")?;
        assert_eq!(imported.doc.artboards[0].name, "U+0041");
        assert_eq!(imported.imported_from.as_deref(), Some(path));
        assert!(app.ui.font_import_coverage.is_none());
        Ok(())
    }

    #[test]
    fn collection_selection_outcome_clears_an_earlier_export_name() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use serde_json::json;

        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = picks::scripted_browser(&mut app);
        app.run("type.createFont", json!({}))?;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.));
        panel.type_into("Characters to import", "A");
        for chosen in [None, Some(1)] {
            panel.click("Choose TTF, OTF, WOFF, WOFF2, TTC, or OTC");
            picker.answer_contents(&[("Poster.ttc", &data)]);
            file_asks::poll(&mut panel.app());
            let mut app = panel.app();
            app.ui.font_import_collection.as_mut().ok_or("Missing collection picker")?.selected = chosen;
            app.ui.font_import_error = Some("Previous failure".into());
            app.ui.font_import_error_export = Some("PDF specimen");
            app.ui.scroll_to_font_import_error = true;
            apply_collection_action(&mut app, &egui::Context::default(), Some(true), true);
            assert_eq!(app.ui.font_import_error_export, None);
            assert!(!app.ui.scroll_to_font_import_error);
            assert!(app.ui.font_import_collection.is_none());
            if chosen.is_none() {
                let error = app.ui.font_import_error.as_deref().ok_or("Missing collection selection error")?;
                assert_eq!(error, "Choose a supported face from the font collection.");
                assert_eq!(panel_error_text(crate::i18n::Lang::EN, app.ui.font_import_error_export, error), error);
                assert!(app.session.documents().is_empty());
            } else {
                assert!(app.ui.font_import_error.is_none());
                assert_eq!(app.session.documents().len(), 1);
            }
        }
        Ok(())
    }

    #[test]
    fn collection_import_rechecks_the_picked_file_and_its_access_scope() -> Result<(), String> {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;
        let folder = crate::tests_folder::Folder::new("collection-import-path");
        let other = crate::tests_folder::Folder::new("collection-import-other");
        let path = folder.join("Poster.ttc");
        let other_path = other.join("unused");
        let roots = AutomationRoots::new(&[path.parent().ok_or("Missing parent")?], &[])?;
        let others = AutomationRoots::new(&[other_path.parent().ok_or("Missing parent")?], &[])?;
        std::fs::write(&path, &data).map_err(|error| error.to_string())?;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let pick = |app: &mut VectorcraftApp| -> Result<PendingCollection, String> {
            confine(roots.as_ref(), || import_picked_font(app, "A", Picked::Paths(vec![path.clone()])))?;
            let mut pending = app.ui.font_import_collection.take().ok_or("Missing face picker")?;
            pending.selected = Some(1);
            Ok(pending)
        };

        let pending = pick(&mut app)?;
        std::fs::write(&path, b"replaced").map_err(|error| error.to_string())?;
        let error = finish_collection_import(&mut app, pending).expect_err("A replacement file must be selected again");
        assert!(error.contains("The selected font collection changed."));
        assert!(app.session.documents().is_empty());
        std::fs::write(&path, data).map_err(|error| error.to_string())?;

        let pending = pick(&mut app)?;
        assert!(confine(others.as_ref(), || finish_collection_import(&mut app, pending)).is_err());
        assert!(app.session.documents().is_empty());
        let pending = pick(&mut app)?;
        finish_collection_import(&mut app, pending)?;
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session.active().and_then(|doc| doc.imported_from.as_deref()), path.to_str());
        Ok(())
    }

    #[test]
    fn old_collection_reads_cannot_replace_a_new_choice_or_reopen_a_closed_picker() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};
        use craft::host::ScriptedFiles;
        use std::sync::Arc;

        let mut source = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut source, "regular")?;
        family_drawing(&mut source, "bold")?;
        let data = export_collection(&source.session, "ttc", None)?.bytes;
        let answer = || Picked::Contents(vec![("Poster.ttc".into(), data.clone())]);

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let picker = Arc::new(ScriptedFiles::held().in_browser());
        picks::install_window_files(&mut app, picker.clone());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let mut studio = Studio { import_characters: "A".into(), ..Default::default() };
        studio.perform_action(&mut app, "import");
        studio.import_characters = "B".into();
        studio.perform_action(&mut app, "import");
        assert_eq!(picker.open(), 2);
        picker.answer(answer());
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_collection.as_ref().ok_or("Missing current face picker")?.params["characters"], "B");
        picker.answer(answer());
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_collection.as_ref().ok_or("Missing current face picker")?.params["characters"], "B");
        assert!(app.session.documents().is_empty());

        studio.perform_action(&mut app, "import");
        let mut panel = Panel::showing(app, show);
        panel.app().ui.font_studio.as_mut().ok_or("Missing Create Font")?.open = false;
        panel.frame();
        panel.app().ui.font_studio.as_mut().ok_or("Missing Create Font")?.open = true;
        picker.answer(answer());
        file_asks::poll(&mut panel.app());
        panel.frame();
        assert!(panel.app().ui.font_import_collection.is_none());
        assert!(panel.app().ui.font_import_pick.is_none());
        assert!(panel.app().session.documents().is_empty());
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
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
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

    /// PDF Specimen writes to the chosen path and records a step after a successful desktop save.
    #[test]
    fn pdf_specimen_saves_the_specimen_where_picked() -> Result<(), String> {
        use crate::panels::actions::{START_RECORDING, STOP_RECORDING};
        use crate::tests::panel_harness::Panel;
        use serde_json::json;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let notice = "The specimen uses 48, 36, 24, 18 and 12 pt. 72 pt did not fit the sample.";
        for browser in [false, true] {
            for (width, right, skipped) in [(300., 260., false), (10000., 9020., true)] {
                let mut doc = Document::new(width, 1000.);
                doc.artboards[0].name = "A".into();
                let layer = doc.layers[0].id;
                let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 200., right, 800.)), Appearance::default_art());
                doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
                let mut session = vectorcraft_engine::Session::new();
                session.add_document(doc, None);
                let mut app = VectorcraftApp::new(session, Default::default());
                app.session.prefs.interface_language = "en".into();
                let picker = if browser { crate::tests::picks::scripted_browser(&mut app) } else { crate::tests::picks::scripted(&mut app) };
                let uid = app.session.active().map(|st| st.uid);
                app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), ..Default::default() });
                let mut panel = Panel::showing(app, show);
                panel.room(egui::vec2(800., 1600.)).frame();
                let recording = panel.app().run(START_RECORDING, json!({}))?;
                let name = recording["name"].as_str().ok_or("no recording name")?;
                let ctx = panel.ctx().clone();
                if !browser {
                    let start = panel.app().session.journal.len();
                    panel.click("PDF Specimen");
                    assert_eq!(picker.requests().len(), 1, "PDF Specimen opens a save panel to cancel");
                    picker.cancel();
                    crate::tests::picks::poll(&mut panel.app(), &ctx);
                    assert!(panel.app().session.journal_for_action(start).is_empty(), "canceling the save records no step");
                }
                panel.click("PDF Specimen");
                panel.frame();
                assert!(!panel.announces(notice), "the size notice waits for the save");
                let request = picker.requests().pop().ok_or("PDF Specimen asks for no file")?;
                assert_eq!(request.file_name.as_deref(), Some("Proof-specimen.pdf"), "the pick suggests a name for the specimen");
                let dir = vectorcraft_testkit::TempDir::new("font-specimen-ui");
                let file = dir.join(if browser { "Proof-specimen.pdf" } else { "Proof.pdf" });
                let picked = if browser { file.clone() } else { dir.join("Proof") };
                let collision = !browser && skipped;
                if collision {
                    std::fs::write(&file, b"existing proof").map_err(|e| e.to_string())?;
                    panel.app().services.exists = Some(std::sync::Arc::new(|path| std::path::Path::new(path).is_file()));
                }
                picker.answer_saved(&picked.to_string_lossy(), None);
                crate::tests::picks::poll(&mut panel.app(), &ctx);
                if collision {
                    assert_eq!(crate::tests::picks::replace_asked(&panel.app()).as_deref(), Some("Proof.pdf"));
                    assert_eq!(std::fs::read(&file).map_err(|e| e.to_string())?, b"existing proof");
                    crate::tests::picks::answer_replace(&mut panel.app(), true);
                }
                let written = if browser {
                    picker.file(&file.to_string_lossy()).ok_or("the browser saved no specimen")?
                } else {
                    assert!(file.is_file(), "a bare save name writes Proof.pdf");
                    assert!(!picked.exists(), "only Proof.pdf is written");
                    std::fs::read(&file).map_err(|e| e.to_string())?
                };
                let error = panel.app().ui.font_studio.as_ref().map(|s| s.error.clone()).unwrap_or_default();
                assert!(written.starts_with(b"%PDF-"), "the picked file holds the specimen PDF; error: {error}");
                panel.frame();
                let reported = panel.statuses().into_iter().find(|message| message.starts_with("The specimen uses "));
                assert_eq!(reported.as_deref(), skipped.then_some(notice), "the panel announces the used sizes after saving, browser: {browser}");
                let mut app = panel.app();
                app.run(STOP_RECORDING, json!({}))?;
                let action = app.ui.actions.actions().iter().find(|action| action.name == name).ok_or("no recorded action")?;
                if browser {
                    assert!(action.steps.is_empty(), "a browser download records no step");
                } else {
                    assert_eq!(action.steps.len(), 1, "only the successful specimen save records a step");
                    assert_eq!(action.steps[0].command, SPECIMEN_COMMAND);
                    assert_eq!(action.steps[0].params["path"], json!(file.to_string_lossy()));
                    assert_eq!(action.steps[0].params["family"], json!("Proof"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_specimen_notice_names_skipped_sizes_below_the_largest() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(Document::new(300., 1000.), None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.session.prefs.interface_language = "en".into();
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        record_specimen_sizes(&mut panel.app(), uid, None, vec![72., 36., 24., 18.]);
        panel.frame();
        assert!(panel.announces("The specimen uses 72, 36, 24 and 18 pt. 48 and 12 pt did not fit the sample."));
    }

    /// Each export of the window, the CSV spacing proof included, clears the size notice of an earlier specimen. The
    /// actions that write no file keep it.
    #[test]
    fn another_export_clears_the_specimen_size_notice() -> Result<(), String> {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        family_drawing(&mut app, "bold")?;
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted(&mut app);
        for action in ["", "spacing", "validate"] {
            studio.specimen_sizes = Some(vec![72., 36.]);
            studio.perform_action(&mut app, action);
            assert!(studio.error.is_empty(), "{action}: {}", studio.error);
            assert!(studio.specimen_sizes.is_some(), "{action:?} keeps the size notice");
        }
        for (index, action) in ["ttf", "otf", "woff", "woff2", "svg", "ufoz", "png", "csv", "pdf", "ttc", "otc"].into_iter().enumerate() {
            studio.specimen_sizes = Some(vec![72., 36.]);
            studio.perform_action(&mut app, action);
            assert!(studio.error.is_empty(), "{action}: {}", studio.error);
            assert_eq!(picker.requests().len(), index + 1, "{action} asks for a file");
            assert!(studio.specimen_sizes.is_none(), "{action} clears the size notice");
            picker.cancel();
            file_asks::poll(&mut app);
        }
        Ok(())
    }

    /// A specimen save that finishes after the settings changed or another export started shows no size notice.
    #[test]
    fn a_late_specimen_save_keeps_the_cleared_size_notice_hidden() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        for (browser, later) in [(true, "settings"), (true, "export"), (true, ""), (false, "settings"), (false, "")] {
            let mut doc = Document::new(10000., 1000.);
            doc.artboards[0].name = "A".into();
            let layer = doc.layers[0].id;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 200., 9020., 800.)), Appearance::default_art());
            doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
            let mut session = vectorcraft_engine::Session::new();
            session.add_document(doc, None);
            let mut app = VectorcraftApp::new(session, Default::default());
            app.session.prefs.interface_language = "en".into();
            let picker = if browser { crate::tests::picks::scripted_browser(&mut app) } else { crate::tests::picks::scripted(&mut app) };
            let uid = app.session.active().map(|st| st.uid);
            app.ui.font_studio = Some(Studio { open: true, uid, family: "Proof".into(), ..Default::default() });
            let mut panel = Panel::showing(app, show);
            panel.room(egui::vec2(800., 1600.)).frame();
            let ctx = panel.ctx().clone();
            panel.click("PDF Specimen");
            panel.frame();
            assert_eq!(picker.requests().len(), 1, "PDF Specimen asks for a file");
            match later {
                "settings" => panel.click("Fit margins to visible outlines"),
                "export" => {
                    panel.click("TTF");
                    assert_eq!(picker.requests().len(), 2, "TTF asks for a file while the specimen save waits");
                    picker.cancel();
                }
                _ => {}
            }
            panel.frame();
            let dir = vectorcraft_testkit::TempDir::new("font-specimen-late");
            picker.answer_saved(&dir.join("Proof.pdf").to_string_lossy(), None);
            crate::tests::picks::poll(&mut panel.app(), &ctx);
            panel.frame();
            let shown = panel.app().ui.font_studio.as_ref().is_some_and(|studio| studio.specimen_sizes.is_some());
            assert_eq!(shown, later.is_empty(), "browser: {browser}, after the click: {later:?}");
        }
        Ok(())
    }

    #[test]
    fn specimen_save_failure_keeps_the_other_drawing_active() -> Result<(), String> {
        use crate::tests::picks::{scripted, scripted_browser};

        for (browser, close_original) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let other = app.session.add_document(Document::new(100., 100.), None);
            let mut studio = family_drawing(&mut app, "regular")?;
            let original = app.session.active_index().ok_or("Missing specimen drawing")?;
            let picker = if browser { scripted_browser(&mut app) } else { scripted(&mut app) };
            app.ui.font_studio = Some(Studio { open: true, ..Default::default() });

            studio.perform_action(&mut app, "pdf");
            assert!(studio.error.is_empty(), "{}", studio.error);
            assert_eq!(picker.requests().len(), 1);
            app.run("document.activate", serde_json::json!({ "index": other }))?;
            if close_original {
                assert!(app.session.close_document(original));
            }

            let error = if browser { "Could not save Poster-specimen.pdf" } else { "Could not show the save dialog." };
            picker.fail(error);
            file_asks::poll(&mut app);
            assert_eq!(app.session.active_index(), Some(other), "browser={browser}, close_original={close_original}");
            assert_eq!(app.ui.font_import_error.as_deref(), Some(error), "browser={browser}, close_original={close_original}");
            assert_eq!(app.ui.status, error, "browser={browser}, close_original={close_original}");
        }
        Ok(())
    }

    #[test]
    fn font_save_errors_show_in_the_panel_with_the_status_bar_hidden() -> Result<(), String> {
        use crate::tests::picks::{scripted, scripted_browser};

        for (format, destination_error) in
            [("pdf", "Choose a specimen destination other than an open drawing."), ("ttf", "Choose a font destination other than an open drawing.")]
        {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let mut studio = family_drawing(&mut app, "regular")?;
            let path = std::env::temp_dir().join(format!("font-save-error.{format}")).to_string_lossy().into_owned();
            app.session.active_mut().ok_or("Missing drawing")?.path = Some(path.clone());
            app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
            app.ui.status_bar = false;

            let browser = scripted_browser(&mut app);
            studio.build(&mut app, format)?;
            let browser_error = "Could not save the font export.";
            browser.fail(browser_error);
            file_asks::poll(&mut app);
            assert_eq!(app.ui.font_import_error.as_deref(), Some(browser_error), "{format} browser save");
            assert_eq!(app.ui.status, browser_error);

            studio.build(&mut app, format)?;
            assert!(app.ui.font_import_error.is_none(), "a new {format} browser save clears the previous error");
            let status_sets = app.ui.status_sets;
            browser.cancel();
            file_asks::poll(&mut app);
            assert!(app.ui.font_import_error.is_none(), "canceling a {format} browser save stays silent");
            assert_eq!(app.ui.status_sets, status_sets);

            let desktop = scripted(&mut app);
            studio.build(&mut app, format)?;
            let picker_error = "Could not show the save dialog.";
            desktop.fail(picker_error);
            file_asks::poll(&mut app);
            assert_eq!(app.ui.font_import_error.as_deref(), Some(picker_error), "{format} desktop picker");
            assert_eq!(app.ui.status, picker_error);

            studio.build(&mut app, format)?;
            assert!(app.ui.font_import_error.is_none(), "a new {format} desktop save clears the previous error");
            desktop.answer_saved(&path, None);
            file_asks::poll(&mut app);
            assert_eq!(app.ui.font_import_error.as_deref(), Some(destination_error), "{format} export command");
            assert!(app.ui.status.ends_with(destination_error), "{format}: {}", app.ui.status);

            studio.build(&mut app, format)?;
            let status_sets = app.ui.status_sets;
            desktop.cancel();
            file_asks::poll(&mut app);
            assert!(app.ui.font_import_error.is_none(), "canceling a {format} desktop save stays silent");
            assert_eq!(app.ui.status_sets, status_sets);
        }
        Ok(())
    }

    /// A browser save that fails after a later export saved names its own export in the panel.
    #[test]
    fn late_save_failure_names_its_export_in_the_panel() -> Result<(), String> {
        use crate::i18n::Lang;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut studio = family_drawing(&mut app, "regular")?;
        let picker = crate::tests::picks::scripted_browser(&mut app);
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });

        studio.perform_action(&mut app, "pdf");
        studio.perform_action(&mut app, "ttf");
        assert_eq!(picker.requests().len(), 2, "both saves wait");
        picker.answer_saved("Poster-Regular.ttf", None);
        file_asks::poll(&mut app);
        assert!(picker.file("Poster-Regular.ttf").is_some(), "the later TTF export saved");
        picker.fail("Could not save the file.");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error_export, Some("PDF specimen"), "the earlier specimen save failed");
        let error = app.ui.font_import_error.as_deref().ok_or("Missing panel error")?;
        assert_eq!(panel_error_text(Lang::EN, app.ui.font_import_error_export, error), "PDF specimen export failed: Could not save the file.");

        studio.perform_action(&mut app, "ttf");
        assert!(app.ui.font_import_error.is_none(), "a new export clears the error");
        picker.fail("Could not save the file.");
        file_asks::poll(&mut app);
        assert_eq!(app.ui.font_import_error_export, Some("TTF font"));

        // An import error names no export.
        studio.import_characters.clear();
        studio.perform_action(&mut app, "import");
        let error = app.ui.font_import_error.as_deref().ok_or("Missing import error")?;
        assert_eq!(app.ui.font_import_error_export, None);
        assert_eq!(panel_error_text(Lang::EN, None, error), "Enter 1 to 256 characters to import.");
        Ok(())
    }

    /// Leaves the error of an earlier specimen export in the open Create Font panel, not yet scrolled to.
    fn leave_specimen_error(app: &mut VectorcraftApp) {
        app.ui.font_studio = Some(Studio { open: true, uid: app.session.active().map(|st| st.uid), ..Default::default() });
        show_in_panel(app, SPECIMEN_COMMAND, export_name("pdf"), "Could not save the file.");
        assert_eq!(app.ui.font_import_error_export, Some("PDF specimen"));
    }

    /// The panel's error, the name of its export and whether the panel still has to scroll to it.
    fn panel_error(app: &VectorcraftApp) -> (Option<&str>, Option<&str>, bool) {
        (app.ui.font_import_error.as_deref(), app.ui.font_import_error_export, app.ui.scroll_to_font_import_error)
    }

    /// Every import and export that clears the panel's error when it starts also clears the name of the failed export,
    /// so a later error cannot show it.
    #[test]
    fn a_new_import_or_export_clears_the_error_with_its_export_name() -> Result<(), String> {
        let mut kept = Vec::new();
        for (action, browser) in
            [("fea-import", true), ("fea-import", false), ("fea-export", true), ("fea-export", false), ("csv", true), ("ttf", false), ("ttc", false)]
        {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            // A collection needs a second style of the family.
            family_drawing(&mut app, "bold")?;
            let mut studio = family_drawing(&mut app, "regular")?;
            let picker = if browser { crate::tests::picks::scripted_browser(&mut app) } else { crate::tests::picks::scripted(&mut app) };
            if action == "csv" {
                studio.build(&mut app, "spacing")?;
            }
            leave_specimen_error(&mut app);

            // `build` runs the action itself, without the reset that `perform_action` makes first for the exports.
            studio.build(&mut app, action).map_err(|error| format!("{action}, browser={browser}: {error}"))?;
            assert_eq!(picker.requests().len(), 1, "{action}, browser={browser}");
            if panel_error(&app) != (None, None, false) {
                kept.push(format!("{action}, browser={browser}: {:?}", panel_error(&app)));
            }
        }
        assert!(kept.is_empty(), "kept from the earlier export: {kept:#?}");

        // An export that its validation stops also clears the earlier export's error.
        let mut app = app_with_artboards(&[]);
        leave_specimen_error(&mut app);
        let mut studio = Studio { sample: "A\n".repeat(21), ..Default::default() };
        studio.perform_action(&mut app, "png");
        assert_eq!(studio.error, "Use 1 to 20 proof lines of up to 80 characters each.");
        assert_eq!(panel_error(&app), (None, None, false), "a stopped export");
        Ok(())
    }

    /// Closing Create Font clears its error with the name of the failed export, so the window opens again without them.
    #[test]
    fn closing_the_panel_clears_the_error_with_its_export_name() -> Result<(), String> {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.prefs.interface_language = "en".into();
        family_drawing(&mut app, "regular")?;
        leave_specimen_error(&mut app);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 800.)).frame();
        assert!(panel.shows_assertive_alert("PDF specimen export failed: Could not save the file."));

        panel.click("Close");
        panel.frame();
        assert!(panel.app().ui.font_studio.as_ref().is_some_and(|studio| !studio.open), "the window closed");
        assert_eq!(panel_error(&panel.app()), (None, None, false));
        Ok(())
    }

    /// A desktop save whose drawing was closed or reverted while its save dialog was open shows why in the panel,
    /// with the status bar hidden, and exports nothing. The panel keeps the English text, which it translates each time
    /// it draws, so a later change of language changes the reason too.
    #[test]
    fn retired_desktop_save_shows_why_in_the_panel() -> Result<(), String> {
        use crate::i18n::LangExt;

        let swedish = crate::i18n::Lang::from_code("sv").ok_or("Missing Swedish")?;
        crate::i18n::set_current(swedish);
        for close in [true, false] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let other = app.session.add_document(Document::new(100., 100.), None);
            let mut studio = family_drawing(&mut app, "regular")?;
            let original = app.session.active_index().ok_or("Missing font drawing")?;
            let picker = crate::tests::picks::scripted(&mut app);
            app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
            app.ui.status_bar = false;

            studio.perform_action(&mut app, "pdf");
            assert!(studio.error.is_empty(), "{}", studio.error);
            let why = if close {
                app.run("document.activate", serde_json::json!({ "index": other }))?;
                assert!(app.session.close_document(original));
                "The document was closed while its file dialog was open"
            } else {
                app.session.active_mut().ok_or("Missing font drawing")?.reverts += 1;
                "The drawing was reverted while its file dialog was open"
            };
            let dir = vectorcraft_testkit::TempDir::new("font-retired-save");
            let path = dir.join("Poster-specimen.pdf");
            picker.answer_saved(&path.to_string_lossy(), None);
            file_asks::poll(&mut app);
            assert_eq!(app.ui.font_import_error.as_deref(), Some(why), "close={close}");
            assert_eq!(app.ui.font_import_error_export, Some("PDF specimen"), "close={close}");
            assert!(app.ui.scroll_to_font_import_error, "close={close}");
            assert_eq!(app.ui.status, crate::i18n::tr(swedish, why), "close={close}");
            assert_ne!(app.ui.status, why, "close={close}: the status bar's text is translated");
            assert!(!path.exists(), "close={close}");
        }
        Ok(())
    }

    #[test]
    fn save_failure_scrolls_the_font_error_into_view_once() -> Result<(), String> {
        use crate::tests::{panel_harness::Panel, picks};

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.prefs.interface_language = "en".into();
        app.ui.status_bar = false;
        let studio = family_drawing(&mut app, "regular")?;
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, ..studio });
        let picker = picks::scripted(&mut app);
        let mut panel = Panel::showing(app, show);
        panel.ctx().global_style_mut(|style| style.animation_time = 0.);
        panel.exact_window(egui::vec2(800., 300.)).frame();
        panel.frame();

        let fully_visible = |panel: &Panel, text| panel.painted_runs(text).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect));
        let export = "PDF Specimen";
        let wheel_at = panel.rect_role("Create Font", craft::ui::contract::Role::DIALOG).center_bottom() - egui::vec2(0., 40.);
        assert!(!fully_visible(&panel, export), "the export starts below the visible area");
        panel.scroll_at(wheel_at, -2000.);
        panel.frame();
        assert!(fully_visible(&panel, export), "scrolling down reveals the export");
        panel.click(export);
        assert_eq!(picker.requests().len(), 1);

        picker.fail("Could not show the save dialog.");
        file_asks::poll(&mut panel.app());
        panel.frame_with(vec![egui::Event::PointerGone]);
        panel.advance(1.);
        panel.frame();
        panel.frame();
        // The alert names the export that failed.
        let error = "PDF specimen export failed: Could not show the save dialog.";
        assert!(panel.shows_assertive_alert(error));
        assert!(fully_visible(&panel, error), "the whole error is inside the Create Font window's visible area");

        panel.scroll_at(wheel_at, -2000.);
        panel.advance(1.);
        panel.frame();
        panel.frame();
        assert!(fully_visible(&panel, export), "the user can scroll back to the export");
        assert!(!panel.painted_runs(error).iter().any(|(rect, clip, _)| clip.intersects(*rect)), "the error scrolls out of view");
        Ok(())
    }

    /// A Create Font widened past a window that then shrinks fits inside the window, and takes its width back when the
    /// window grows again.
    #[test]
    fn resized_create_font_fits_the_window_and_recovers_its_width() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio { open: true, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        let wide_room = egui::vec2(2000., 900.);
        let narrow_room = egui::vec2(800., wide_room.y);
        let dialog = |panel: &Panel| panel.rect_role("Create Font", Role::DIALOG);
        panel.room(wide_room).frame();
        panel.frame();

        let initial = dialog(&panel);
        let grip = initial.right_center() - egui::vec2(1., 0.);
        let drag = (narrow_room.x + 160. - initial.width()).max(160.);
        panel.drag_hold_between(grip, grip + egui::vec2(drag, 0.));
        panel.release();
        let widened = dialog(&panel);
        assert!(widened.width() > initial.width(), "dragging the right edge widens the dialog");

        panel.room(narrow_room).frame();
        panel.frame();
        let window = panel.ctx().content_rect();
        let fitted = dialog(&panel);
        assert!(widened.width() > window.width(), "the saved width exceeds the smaller window");
        assert!(window.contains_rect(fitted), "{fitted:?} fits inside {window:?}");

        panel.room(wide_room).frame();
        panel.frame();
        assert_eq!(dialog(&panel).width(), widened.width(), "the wider window restores the drag width");
    }

    /// Dragging the dialog inward keeps the glyph metrics row visible and the resulting width stable.
    #[test]
    fn create_font_resize_keeps_reset_metrics_visible() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        let mut studio = Studio { open: true, uid, ..Default::default() };
        studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 600, left_bearing: 20 });
        app.ui.font_studio = Some(studio);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(1600., 1600.)).frame();
        panel.click("Glyph metrics");
        panel.advance(1.);
        panel.frame();

        let dialog = |panel: &Panel| panel.rect_role("Create Font", Role::DIALOG);
        let grip = dialog(&panel).right_center() - egui::vec2(1., 0.);
        panel.drag_hold_between(grip, grip + egui::vec2(200., 0.));
        panel.release();
        let wide = dialog(&panel);
        let grip = wide.right_center() - egui::vec2(1., 0.);
        panel.drag_hold_between(grip, egui::pos2(wide.left() + wide.width() * 0.1, grip.y));
        panel.release();
        for _ in 0..3 {
            panel.advance(0.1);
            panel.frame();
        }

        let narrow = dialog(&panel);
        let reset = panel.rect("Reset metrics A");
        assert!(narrow.width() < wide.width(), "dragging the right edge narrows the dialog");
        assert!(reset.is_positive() && narrow.contains_rect(reset), "the whole Reset metrics button fits inside the dialog");
        let floor = panel.app().ui.font_studio.as_ref().unwrap().min_dialog_width;
        for _ in 0..6 {
            panel.advance(0.1);
            panel.frame();
            let current_floor = panel.app().ui.font_studio.as_ref().unwrap().min_dialog_width;
            assert!((dialog(&panel).width() - narrow.width()).abs() < 0.5, "the dialog width stays stable");
            assert!((current_floor - floor).abs() < 0.5, "the body width floor stays stable");
        }

        panel.focus("Reset metrics A");
        assert!(panel.focused("Reset metrics A"), "Reset metrics A receives focus");
        let ctx = panel.ctx();
        let reset = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id)).expect("Reset metrics A has a focused response");
        assert!(dialog(&panel).contains_rect(reset.rect), "the unclipped Reset metrics button fits inside the dialog");
        assert!(
            reset.interact_rect.expand(0.5).contains_rect(reset.rect) && reset.rect.expand(0.5).contains_rect(reset.interact_rect),
            "the Reset metrics interaction rect matches the unclipped rect within 0.5 points"
        );

        // The wrapped rows make the body taller than the dialog; the body scrolls to an action below the view.
        for action in ["Save Settings", "OTC"] {
            panel.focus(action);
            for _ in 0..6 {
                panel.advance(0.1);
                panel.frame();
            }
            assert!(panel.focused(action) && focused_shows_whole(&panel), "{action} scrolls into the narrowed dialog's view");
        }
    }

    /// In a constrained window, the primary actions stay keyboard reachable and uncut.
    #[test]
    fn create_font_actions_fit_in_a_narrow_window() {
        let mut panel = studio_with_a_clean_glyph();
        panel.ctx().global_style_mut(|style| {
            style.animation_time = 0.;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        panel.exact_window(egui::vec2(320., 1600.)).frame();
        panel.frame();

        // The first control in the dialog's body.
        panel.focus("Import font outlines");
        assert!(panel.focused("Import font outlines"), "Import font outlines receives focus");
        for action in ["Save Settings", "Spacing proof", "Validate TTF", "Check Outlines", "Web font package", "OTC"] {
            let mut path = Vec::new();
            for _ in 0..200 {
                panel.key(egui::Key::Tab, egui::Modifiers::NONE);
                path.push(panel.focus_stop());
                if panel.focused(action) {
                    break;
                }
            }
            panel.frame();
            panel.frame();
            assert!(panel.focused(action), "Tab reaches {action}, not {} through {path:#?}", panel.focus_stop());
            assert!(focused_shows_whole(&panel), "{action} fits inside the narrow scroll view");
        }
        assert!(panel.rect("Validate TTF").top() > panel.rect("Save Settings").top(), "the action row wraps");

        // With every section open no row is wider than the dialog, and Tab goes through all the controls without losing
        // the focus.
        panel.exact_window(egui::vec2(320., 8000.)).frame();
        panel.frame();
        let mut app = panel.app();
        let studio = app.ui.font_studio.as_mut().expect("Create Font is open");
        studio.sample = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".into();
        studio.pairs = "AA -60".into();
        studio.auto_space = true;
        studio.instance_name = "Semibold".into();
        studio.features.weight_masters = "A=B".into();
        studio.features.alternates = "A=B".into();
        studio.features.layers = "A=B#FF0000".into();
        studio.features.palettes = vec![Default::default()];
        studio.features.preview_palette = 1;
        studio.features.width_axis = true;
        studio.features.preview_width = 90;
        studio.features.slant_axis = true;
        studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 600, left_bearing: 20 });
        drop(app);
        panel.frame();
        for section in [
            "Import font outlines",
            "Font metadata",
            "Glyph components and anchors",
            "Assign glyph artboards",
            "Font metrics",
            "Family style",
            "Glyph metrics",
            "Linked glyph metrics",
            "Edit kerning pairs",
            "Apply kerning to groups",
            "Glyph coverage",
            "Character set coverage",
            "OpenType features",
            "Small caps, fractions and contextual alternates",
            "Color palettes",
            "Unicode variation sequences",
        ] {
            panel.click(section);
            panel.advance(1.);
            panel.frame();
            let floor = panel.app().ui.font_studio.as_ref().map(|studio| studio.min_dialog_width);
            assert_eq!(floor, Some(0.), "the rows of {section} fit the dialog");
        }

        panel.focus("Import font outlines");
        let mut path = Vec::new();
        for _ in 0..250 {
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            path.push(panel.focus_name().unwrap_or_else(|| panel.focus_stop()));
            assert!(focused_shows_whole(&panel), "every control holds the focus and shows whole: {path:#?}");
            if panel.focused("OTC") {
                break;
            }
        }
        assert!(panel.focused("OTC"), "Tab reaches the last action through {path:#?}");
        for control in [
            "Characters to import",
            "Version (for example 1.025)",
            "License text",
            "Components (Á=A+´@300:720)",
            "Mark anchors (choose top or bottom)",
            "Family",
            "Characters to assign",
            "Sample",
            "Baseline from top (1,000 units)",
            "Ascender",
            "Space advance",
            "Style",
            "Weight",
            "Style name",
            "Set instance",
            "Intermediate master rules at this weight (A=B)",
            "Width axis",
            "Preview width (%)",
            "Slant axis",
            "Preview slant (degrees)",
            "Fit margins to visible outlines",
            "Margin on each side",
            "Target gap",
            "Suggest Kerning",
            "Character for custom metrics",
            "Set custom metrics",
            "Advance A",
            "Left bearing A",
            "Reset metrics A",
            "Target character",
            "Target metric",
            "Source character",
            "Source metric",
            "Scale",
            "Offset",
            "Set metric link",
            "Kerning pair",
            "Kerning adjustment in font units",
            "Left characters",
            "Right characters",
            "Set all combinations",
            "Characters to check",
            "Character set",
            "Character set name",
            "Find a glyph by character or code point",
            "Filter glyph artboards",
            "Import Feature File…",
            "Export Feature File…",
            "Alternates (A=BC)",
            "Weight masters (A=B)",
            "Preview alternate (0 for original)",
            "Preview weight",
            "Small caps (a=ᴀ)",
            "Stylistic set",
            "Replacements (A=B)",
            "Preview small caps",
            "Move A layer 1 up",
            "Move A layer 1 down",
            "Preview palette",
            "Add palette",
            "Remove palette",
            "Red #FF0000",
            "Green #FF0000",
            "Blue #FF0000",
            "Variation base character (U+0041)",
            "Variation selector (U+FE00)",
            "Alternate glyph name",
            "Set variation sequence",
            "Save Settings",
            "Check Outlines",
            "Web font package",
        ] {
            assert!(path.iter().any(|stop| stop == control), "Tab stops at {control}: {path:#?}");
        }
        // A slider and its number field share a caption, and two sections have a kerning adjustment field.
        for shared in [
            "Baseline from top (1,000 units)",
            "Preview width (%)",
            "Preview slant (degrees)",
            "Margin on each side",
            "Target gap",
            "Preview alternate (0 for original)",
            "Preview weight",
            "Kerning adjustment in font units",
        ] {
            assert_eq!(path.iter().filter(|stop| *stop == shared).count(), 2, "Tab stops at both controls named {shared}: {path:#?}");
        }

        // The slider of the width axis and its number field follow the check box.
        panel.focus("Width axis");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        for (from, key, to) in
            [(90, egui::Key::ArrowDown, 89), (90, egui::Key::ArrowUp, 91), (75, egui::Key::ArrowDown, 75), (100, egui::Key::ArrowUp, 100)]
        {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                studio.features.preview_width = from;
                // The result of a glyph check, which a changed setting clears.
                studio.mapped = "A".into();
            }
            panel.key(key, egui::Modifiers::NONE);
            let app = panel.app();
            let studio = app.ui.font_studio.as_ref().expect("Create Font is open");
            assert_eq!(studio.features.preview_width, to, "{key:?} steps the width from {from} by one within its range");
            assert_eq!(studio.mapped.is_empty(), from != to, "{key:?} from {from} clears the results only when the width changes");
        }
    }

    /// In a constrained window, the Style name field of a named weight moves to its own line at the width of the Family
    /// field instead of shrinking into the rest of the row.
    #[test]
    fn style_name_keeps_its_width_in_a_narrow_window() {
        use craft::ui::contract::Role;

        let mut panel = studio_with_a_clean_glyph();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.family = "Proof".into();
            studio.instance_name = "Semibold".into();
            studio.features.weight_masters = "A=B".into();
        }
        panel.exact_window(egui::vec2(320., 1600.)).frame();
        panel.click("Family style");
        panel.advance(1.);
        panel.frame();

        let family = panel.rect_role_with_value(Role::TEXT_INPUT, "Proof");
        let name = panel.rect_role_with_value(Role::TEXT_INPUT, "Semibold");
        // The section's indent takes a little of the width.
        assert!(name.width() > family.width() * 0.75, "Style name is {} wide beside a {} wide Family", name.width(), family.width());
    }

    /// The layer order and replacement color rows of Color palettes wrap in a narrow dialog.
    #[test]
    fn color_palette_rows_wrap_in_a_narrow_dialog() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = app_with_artboards(&[Rect::new(400., 0., 675., 275.)]);
        let doc = app.session.active().unwrap().doc.clone();
        app.ui.font_studio = Some(Studio {
            sequence: "AB".into(),
            features: Features { layers: "A=B#FF0000".into(), palettes: vec![Default::default()], preview_palette: 1, ..Default::default() },
            ..Default::default()
        });
        let mut panel = Panel::showing(app, move |app, ui| {
            if let Some(studio) = app.ui.font_studio.as_mut() {
                edit_palettes(ui, studio, &doc, crate::i18n::Lang::EN);
            }
        });
        panel.room(egui::vec2(200., 1000.)).frame();
        panel.click("Color palettes");
        panel.advance(1.);
        panel.frame();

        for (first, last) in [("Move A layer 1 up", "Move A layer 1 down"), ("Red #FF0000", "Blue #FF0000")] {
            let top = |text: &str| panel.painted(text).first().unwrap_or_else(|| panic!("{text} is painted")).top();
            assert!(top(last) > top(first), "{last} wraps below {first}");
        }
    }

    /// The body stops scrolling to a focused control that a clip keeps cutting off, at the side or at the bottom.
    #[test]
    fn focus_reveal_stops_when_scrolling_cannot_clear_the_clip() {
        use crate::tests::panel_harness::Panel;

        const LABEL: &str = "Clipped control";
        for clip_vertically in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui.font_studio = Some(Studio::default());
            let mut panel = Panel::showing(app, move |app, ui| {
                egui::ScrollArea::both().show(ui, |ui| {
                    let (id, rect) = ui.allocate_space(egui::vec2(120., 48.));
                    let body_clip = ui.clip_rect();
                    let mut control_clip = rect.intersect(body_clip);
                    if clip_vertically {
                        control_clip.max.y = rect.center().y;
                    } else {
                        control_clip.max.x = rect.center().x;
                    }
                    ui.set_clip_rect(control_clip);
                    let control = ui.interact(rect, id, egui::Sense::click());
                    control.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, LABEL));
                    ui.set_clip_rect(body_clip);
                    reveal_focused(ui, &mut app.ui.font_studio.as_mut().unwrap().reveal);
                });
            });
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            assert!(panel.focused(LABEL), "Tab focuses the clipped control");
            panel.frame();
            assert!(
                panel.app().ui.font_studio.as_ref().unwrap().reveal.as_ref().is_some_and(|reveal| reveal.last_attempt.is_some()),
                "the body attempts to reveal the clipped control"
            );
            for _ in 0..4 {
                panel.advance(1.);
                panel.frame();
            }
            assert!(panel.focused(LABEL), "the clipped control keeps focus");
            assert!(!focused_shows_whole(&panel), "the control remains clipped");
            assert!(
                panel.app().ui.font_studio.as_ref().unwrap().reveal.is_none(),
                "the reveal stops retrying with vertical clipping set to {clip_vertically}"
            );
        }
    }

    /// Focusing a distant row scrolls the inner list and then reveals the row in the outer body.
    #[test]
    fn focus_reveal_follows_a_row_outside_the_body_layout() {
        use crate::tests::panel_harness::Panel;

        const LABEL: &str = "Last glyph metric";
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio::default());
        let mut panel = Panel::new(app, |app, ui| {
            egui::ScrollArea::vertical().max_height(100.).animated(false).show(ui, |ui| {
                ui.add_space(70.);
                let row = egui::ScrollArea::vertical()
                    .max_height(90.)
                    .animated(false)
                    .show(ui, |ui| {
                        for index in 0..24 {
                            ui.label(format!("Glyph metric {index}"));
                        }
                        let row = ui.button(LABEL);
                        if ui.input(|input| input.key_pressed(egui::Key::End)) {
                            row.request_focus();
                        }
                        if row.gained_focus() {
                            row.scroll_to_me(None);
                        }
                        row
                    })
                    .inner;
                ui.add_space(60.);
                if row.gained_focus() {
                    assert!(!ui.min_rect().intersects(row.rect), "the focused row starts beyond the body layout");
                    assert!(!row.interact_rect.is_positive(), "the inner list hides the entire row");
                }
                reveal_focused(ui, &mut app.ui.font_studio.as_mut().unwrap().reveal);
            });
        });
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(panel.focused(LABEL), "the last row keeps keyboard focus");
        assert!(focused_shows_whole(&panel), "the inner list and the body reveal the whole row");
    }

    /// A sizing pass and a measuring pass leave a pending focus reveal for the painted pass, which scrolls the control
    /// into view.
    #[test]
    fn focus_reveal_waits_for_the_painted_pass() {
        use craft::ui::runtime::measure;

        use crate::tests::panel_harness::Panel;

        const LABEL: &str = "Clipped control";
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.ui.font_studio = Some(Studio::default());
        let mut panel = Panel::new(app, |app, ui| {
            egui::ScrollArea::vertical().max_height(100.).animated(false).show(ui, |ui| {
                ui.add_space(80.);
                let (id, rect) = ui.allocate_space(egui::vec2(120., 48.));
                let control = ui.interact(rect, id, egui::Sense::click());
                control.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, LABEL));
                ui.add_space(60.);

                let pending = &mut app.ui.font_studio.as_mut().unwrap().reveal;
                if control.has_focus() && !control.gained_focus() && pending.as_ref().is_some_and(|reveal| reveal.last_attempt.is_none()) {
                    assert!(control.interact_rect.bottom() < rect.bottom(), "the viewport clips the focused control");
                    let still_pending =
                        |pending: &Option<FocusReveal>| pending.as_ref().is_some_and(|reveal| reveal.id == id && reveal.last_attempt.is_none());
                    let mut sizing = ui.new_child(egui::UiBuilder::new().sizing_pass().invisible());
                    sizing.expand_to_include_rect(rect);
                    reveal_focused(&mut sizing, pending);
                    assert!(still_pending(pending), "egui sizing leaves the reveal pending");

                    let ctx = ui.ctx().clone();
                    measure::run(&ctx, || reveal_focused(ui, pending));
                    assert!(still_pending(pending), "craft measuring leaves the reveal pending");
                }
                reveal_focused(ui, pending);
            });
        });
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(panel.focused(LABEL), "the control keeps keyboard focus");
        assert!(focused_shows_whole(&panel), "the painted pass scrolls the control into view");
    }

    /// Tabbing to a font metadata field scrolls the whole field into view.
    #[test]
    fn tab_scrolls_font_metadata_fields_into_view() {
        use craft::ui::contract::Role;
        use vectorcraft_engine::font_export::FontMetadata;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        let license_url = "https://license.example/terms";
        let license = "License body text";
        let features = Features {
            metadata: FontMetadata { license_url: license_url.into(), license: license.into(), ..Default::default() },
            ..Default::default()
        };
        app.ui.font_studio = Some(Studio { open: true, uid, features, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        let fields = [("License website", Role::TEXT_INPUT, license_url), ("License text", Role::MULTILINE_TEXT_INPUT, license)];
        // The field lies wholly inside the dialog, which clips its scrolled body, and inside the window.
        let whole = |panel: &Panel, role: Role, value: &str| {
            let rect = panel.rect_role_with_value(role, value);
            panel.ctx().content_rect().contains_rect(rect) && panel.rect_role("Create Font", Role::DIALOG).contains_rect(rect)
        };
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.ctx().global_style_mut(|style| {
            style.animation_time = 0.;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        panel.click("Font metadata");
        panel.frame();
        for (name, role, value) in fields {
            assert!(whole(&panel, role, value), "opening Font metadata in a tall window shows all of {name}");
        }

        // More open sections make the body longer than a short window, and the wheel takes it to its end.
        for section in ["OpenType features", "Glyph metrics"] {
            panel.click(section);
            panel.frame();
        }
        panel.exact_window(egui::vec2(800., 400.)).frame();
        panel.frame();
        let body = panel.rect("Font metadata").center();
        for _ in 0..40 {
            panel.scroll_at(body, -120.);
        }
        panel.end_wheel();
        for (name, role, value) in fields {
            assert!(!whole(&panel, role, value), "at the end of the dialog's scroll {name} is out of sight");
        }
        for (name, role, value) in fields {
            for _ in 0..64 {
                panel.key(egui::Key::Tab, egui::Modifiers::NONE);
                if panel.focused_role_with_value(role, value) {
                    break;
                }
            }
            panel.frame();
            panel.frame();
            assert!(panel.focused_role_with_value(role, value), "Tab reaches {name}");
            assert!(whole(&panel, role, value), "focused {name} scrolls into the dialog");
            assert!(focused_shows_whole(&panel), "no clip cuts off focused {name}");
        }
    }

    #[test]
    fn check_outlines_lists_issues_by_glyph_and_opens_the_artboard() {
        use crate::tests::panel_harness::Panel;
        use craft_geom::{BezPath, PathData};

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id = doc.next_artboard_id();
        board.name = "B".into();
        board.rect = Rect::new(340., 0., 640., 500.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        let mut open = BezPath::new();
        open.move_to((40., 60.));
        open.line_to((200., 60.));
        open.line_to((200., 300.));
        for (index, path) in [PathData::from_bezpath(&open), shapes::rectangle(Rect::new(400., 60., 660., 300.))].into_iter().enumerate() {
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).unwrap();
        }
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.run("type.createFont", serde_json::json!({})).unwrap();
        let revision = app.session.active().unwrap().revision;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Check Outlines");
        panel.frame();
        assert!(panel.shows("Glyphs with outline issues 2. Outline issues 2."));
        assert!(!panel.painted("Close all paths on this artboard.").is_empty());
        assert!(!panel.painted("The outline extends outside its artboard.").is_empty());
        assert_eq!(panel.app().session.active().unwrap().revision, revision);
        panel.click("B  U+0042 Go to glyph artboard");
        panel.frame();
        assert_eq!(panel.app().view().map(|view| view.artboard), Some(1));
        assert!(panel.shows("Active glyph artboard B"));
    }

    #[test]
    fn master_compatibility_shows_the_selected_pair_and_expires_after_an_edit() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id = doc.next_artboard_id();
        board.name = "B".into();
        board.rect = Rect::new(340., 0., 640., 500.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        for (index, rect) in [Rect::new(40., 60., 200., 300.), Rect::new(380., 50., 570., 320.)].into_iter().enumerate() {
            let node = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::default_art());
            doc.insert(Some(layer), index, node).unwrap();
        }
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.run("type.createFont", serde_json::json!({})).unwrap();
        let revision = app.session.active().unwrap().revision;
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        {
            let mut app = panel.app();
            let mut studio = app.ui.font_studio.take().unwrap();
            studio.features.weight_masters = "A=B".into();
            studio.master_view.character = "A".into();
            studio.perform_action(&mut app, "master-view");
            app.ui.font_studio = Some(studio);
        }
        panel.frame();
        // The comparison is below the export and outline-audit sections of the scrollable dialog.
        let wheel_at = panel.rect_role("Create Font", craft::ui::contract::Role::DIALOG).center_bottom() - egui::vec2(0., 40.);
        panel.scroll_at(wheel_at, -2000.);
        panel.advance(1.);
        panel.frame();
        // Static labels report their text as an accessibility value, not a name.
        assert!(panel.shows_value("Master Compatibility"), "{:?}", panel.values());
        assert!(panel.shows_value("Select a point to show its correspondence."), "{:?}", panel.values());
        assert!(panel.shows_role("Master outline comparison", craft::ui::contract::Role::GRAPHICS_OBJECT));
        let first = panel.description("Master outline comparison").unwrap();
        assert!(first.contains("Contour 1") && first.contains("Contour start"));
        assert!(panel.take_said().contains(&first), "opening the comparison announces its first point");
        panel.click("Next point");
        panel.frame();
        let next = panel.description("Master outline comparison").unwrap();
        assert_ne!(first, next);
        assert!(panel.take_said().contains(&next), "point navigation announces the new correspondence");
        assert_eq!(panel.app().session.active().unwrap().revision, revision, "the view does not edit the drawing");
        panel.app().session.active_mut().unwrap().revision += 1;
        panel.frame();
        assert!(!panel.shows_value("Select a point to show its correspondence."), "the old comparison is no longer displayed");
    }

    /// The Create Font dialog on a document with one glyph that has no outline issues.
    fn studio_with_a_clean_glyph() -> crate::tests::panel_harness::Panel {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(40., 60., 200., 300.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.run("type.createFont", serde_json::json!({})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel
    }

    #[test]
    fn check_outlines_reports_draft_variation_mapping_errors() {
        let mut panel = studio_with_a_clean_glyph();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.features.variation_sequences =
                vec![vectorcraft_engine::font_export::VariationSequence { base: 'A', selector: '\u{FE01}', glyph: Some("missing".into()) }];
        }
        panel.frame();
        panel.click("Check Outlines");
        panel.frame();
        let audit = panel.app().ui.font_studio.as_ref().and_then(|studio| studio.audit.as_ref().map(|(_, audit)| audit.clone()));
        assert!(audit.and_then(|audit| audit.variation_error).is_some_and(|error| error.contains("missing")));
        assert!(!panel.shows("No outline issues found."));
    }

    /// Each outline check is announced, also when the report keeps its text.
    #[test]
    fn every_outline_check_is_announced() {
        let mut panel = studio_with_a_clean_glyph();
        panel.take_said();
        for check in ["first", "second"] {
            panel.click("Check Outlines");
            panel.frame();
            assert_eq!(panel.take_said(), ["No outline issues found."], "the {check} check is announced");
        }
        assert!(!panel.is_live("No outline issues found."), "the notice is not a second live region");
    }

    /// The report stays when the check itself changed the document's revision by laying it out in new fonts.
    #[test]
    fn an_outline_check_is_kept_after_a_font_update() {
        let mut panel = studio_with_a_clean_glyph();
        // A font update between the last frame and the check changes the revision the panel last read.
        {
            let mut app = panel.app();
            let mut studio = app.ui.font_studio.take().unwrap();
            app.session.active_mut().unwrap().revision += 1;
            studio.perform_action(&mut app, "audit");
            app.ui.font_studio = Some(studio);
        }
        panel.frame();
        assert!(panel.shows("No outline issues found."), "the report reads the updated fonts");
        // A later change clears the report.
        panel.app().session.active_mut().unwrap().revision += 1;
        panel.frame();
        panel.frame();
        assert!(!panel.shows("No outline issues found."));
    }

    /// An error that does not come from a component recipe is not shown as one.
    #[test]
    fn outline_check_shows_a_metrics_error_without_blaming_component_rules() {
        use crate::tests::panel_harness::Panel;
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let error = "Use a mapped glyph and metrics within 16,000 font units.\nZ";
        let audit = vectorcraft_engine::font_export::OutlineAudit { component_error: Some(error.into()), ..Default::default() };
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut announce_next = true;
        let mut panel = Panel::showing(app, move |_, ui| {
            show_outline_audit(ui, &audit, &mut 0, &mut announce_next, crate::i18n::Lang::EN);
        });
        panel.frame();
        let message = "Some checks of the font settings did not finish. Use a mapped glyph and metrics within 16,000 font units. Z";
        assert!(panel.shows(message));
        assert_eq!(panel.take_said(), [message]);
    }

    /// A point inside the canvas and clear of its scroll bars, near one of its corners, that no window layer such as the
    /// Create Font dialog covers.
    fn canvas_point_beside_create_font(window: &crate::tests::panel_harness::Panel) -> egui::Pos2 {
        let Some(canvas) = window.app().canvas_view().map(|view| view.rect) else { panic!("the canvas shows the document") };
        let (bar_x, bar_y) = window.app().canvas.scroll_bar_strips;
        let inner = egui::Rect::from_min_max(canvas.min, canvas.max - egui::vec2(bar_x, bar_y)).shrink(8.);
        let corners = [inner.left_top(), inner.right_top(), inner.left_bottom(), inner.right_bottom()];
        let uncovered = |corner: &egui::Pos2| window.ctx().layer_id_at(*corner).is_some_and(|layer| layer.order == egui::Order::Background);
        let Some(point) = corners.into_iter().find(uncovered) else { panic!("a window layer covers every corner of the canvas at {canvas:?}") };
        point
    }

    /// Whether the focused control shows whole: no clip around it, of the dialog's body or of a list inside it, cuts
    /// any of it off, and it lies inside the window.
    fn focused_shows_whole(panel: &crate::tests::panel_harness::Panel) -> bool {
        let ctx = panel.ctx();
        let focused = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id));
        focused.is_some_and(|control| control.interact_rect.contains_rect(control.rect.shrink(0.5)) && ctx.content_rect().contains_rect(control.rect))
    }

    /// The wheel over Create Font scrolls the dialog and never reaches the canvas behind it, at either end of the
    /// dialog's scroll.
    #[test]
    fn the_wheel_over_create_font_does_not_move_the_canvas_behind_it() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, ..Default::default() });
        let mut window = Panel::new(app, |app, ui| app.ui(ui));
        window.exact_window(egui::vec2(1200., 480.)).frame();
        window.ctx().global_style_mut(|style| {
            style.animation_time = 0.;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        window.frame();
        window.click("Font metadata");
        window.frame();
        let view = |window: &Panel| window.app().canvas_view().map(|view| (view.center, view.zoom, view.rotation));
        let row_y = |window: &Panel| window.rect("Suggest Kerning").center().y;
        let dialog = window.rect_role("Create Font", Role::DIALOG);
        let at = dialog.center();
        assert!(at.y > window.rect("Font metadata").bottom(), "the wheel starts inside the body below the title");
        assert!(row_y(&window) > dialog.bottom(), "the tracked row starts below the viewport");
        // The same wheel over the canvas beside the dialog scrolls the canvas.
        let beside = canvas_point_beside_create_font(&window);
        let start = view(&window);
        window.scroll_at(beside, -120.);
        window.end_wheel();
        assert_ne!(view(&window), start, "a wheel over the canvas beside Create Font scrolls the canvas");
        let before = view(&window);
        let top = row_y(&window);
        for dy in [-120., 120.] {
            let start_y = row_y(&window);
            let mut steps = 0;
            let limit = loop {
                assert!(steps < 32, "the body reaches its scroll limit for a wheel of {dy}");
                steps += 1;
                let previous = row_y(&window);
                window.scroll_at(at, dy);
                assert_eq!(view(&window), before, "a wheel of {dy} over Create Font leaves the canvas view as it was");
                let current = row_y(&window);
                if current == previous {
                    break current;
                }
            };
            assert!((limit - start_y) * dy > 0., "the body moves in the wheel direction before reaching its limit");
            window.scroll_at(at, dy);
            window.end_wheel();
            assert_eq!(row_y(&window), limit, "another wheel of {dy} leaves the body at its limit");
            assert_eq!(view(&window), before, "another wheel of {dy} at the limit leaves the canvas view unchanged");
        }
        assert_eq!(row_y(&window), top, "wheeling up returns the body to its starting position");
    }

    /// Between the rows of Create Font, the pointer shows the dialog's arrow, not the cursor of the Type tool on the
    /// canvas behind it.
    #[test]
    fn the_canvas_tool_cursor_does_not_show_over_create_font() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, ..Default::default() });
        app.select_tool("type");
        let mut window = Panel::new(app, |app, ui| app.ui(ui));
        window.room(egui::vec2(1200., 640.)).frame();
        window.frame();
        let fit = window.rect("Fit margins to visible outlines");
        let button = window.rect("Suggest Kerning");
        // A canvas point outside the dialog, and the gap between two of the dialog's rows.
        let clear = canvas_point_beside_create_font(&window);
        let gap = egui::pos2(button.center().x, (fit.bottom() + button.top()) / 2.);
        assert!(button.top() > fit.bottom(), "the Suggest Kerning row follows the checkbox's row");
        window.frame_with(vec![egui::Event::PointerMoved(clear)]);
        window.frame();
        let tool = window.cursor();
        window.frame_with(vec![egui::Event::PointerMoved(gap)]);
        window.frame();
        let over = window.cursor();
        assert_ne!(tool, egui::CursorIcon::Default, "the Type tool shows its own cursor over the canvas");
        assert_ne!(over, tool, "the Type tool's cursor shows over the dialog");
        assert_ne!(over, egui::CursorIcon::Text, "a text cursor shows between the dialog's rows");
    }

    /// Resetting a glyph's custom metrics from the keyboard puts the focus back in the character field.
    #[test]
    fn resetting_custom_metrics_from_the_keyboard_focuses_the_character_field() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        let mut studio = Studio { open: true, uid, metric_character: "Q".into(), ..Default::default() };
        studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 600, left_bearing: 20 });
        app.ui.font_studio = Some(studio);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Glyph metrics");
        panel.frame();
        assert!(!panel.focused_role_with_value(Role::TEXT_INPUT, "Q"), "the character field starts without the focus");
        panel.focus("Reset metrics A");
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        panel.frame();
        let left = panel.app().ui.font_studio.as_ref().map(|s| s.features.glyph_metrics.len());
        assert_eq!(left, Some(0), "Space on Reset metrics A removes A's metrics");
        assert!(panel.focused_role_with_value(Role::TEXT_INPUT, "Q"), "the character field takes the focus back");
    }

    /// Escape in a font metadata field leaves the field and keeps what was typed.
    #[test]
    fn escape_in_a_metadata_field_keeps_the_typed_text() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        app.ui.font_studio = Some(Studio { open: true, uid, ..Default::default() });
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.click("Font metadata");
        panel.frame();
        let field = panel.rect_role("Copyright", craft::ui::contract::Role::MULTILINE_TEXT_INPUT);
        panel.click_at(field.center());
        panel.type_text("Proof Foundry");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        assert!(!panel.focused("Copyright"), "Escape leaves the field");
        let copyright = panel.app().ui.font_studio.as_ref().map(|s| s.features.metadata.copyright.clone());
        assert_eq!(copyright.as_deref(), Some("Proof Foundry"), "the typed copyright stays after Escape");
    }

    /// Tab to a glyph's Reset button in a short Create Font scrolls the dialog's body until the button shows.
    #[test]
    fn tab_scrolls_glyph_metric_controls_into_view() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        let mut studio = Studio { open: true, uid, ..Default::default() };
        studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 600, left_bearing: 20 });
        app.ui.font_studio = Some(studio);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        panel.ctx().global_style_mut(|style| {
            style.animation_time = 0.;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        for section in ["Font metadata", "OpenType features", "Glyph metrics"] {
            panel.click(section);
            panel.frame();
        }
        panel.exact_window(egui::vec2(800., 400.)).frame();
        panel.frame();
        let reset = "Reset metrics A";
        let shown = |panel: &Panel| panel.rect_role("Create Font", Role::DIALOG).contains_rect(panel.rect(reset));
        assert!(!shown(&panel), "in a short window {reset} starts out of sight");
        panel.focus("Font metadata");
        for _ in 0..200 {
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            if panel.focused(reset) {
                break;
            }
        }
        panel.frame();
        panel.frame();
        assert!(panel.focused(reset), "Tab reaches {reset}");
        assert!(shown(&panel), "focused {reset} scrolls into the dialog");
        assert!(focused_shows_whole(&panel), "no clip cuts off focused {reset}");
    }

    /// Shift+Tab back into a long glyph metrics list focuses its last row, which the list and then the dialog's body
    /// scroll into sight, with their scroll animations running.
    #[test]
    fn shift_tab_into_a_long_glyph_metrics_list_shows_its_last_row() {
        use crate::tests::panel_harness::Panel;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.run("file.new", serde_json::json!({"width": 300, "height": 500})).is_ok());
        let uid = app.session.active().map(|st| st.uid);
        let mut studio = Studio { open: true, uid, ..Default::default() };
        for ch in 'A'..='T' {
            studio.features.glyph_metrics.insert(ch, GlyphMetrics { advance: 600, left_bearing: 20 });
        }
        app.ui.font_studio = Some(studio);
        let mut panel = Panel::showing(app, show);
        panel.room(egui::vec2(800., 1600.)).frame();
        for section in ["Font metadata", "Glyph metrics", "Edit kerning pairs"] {
            panel.click(section);
            panel.advance(1.);
            panel.frame();
        }
        panel.exact_window(egui::vec2(800., 500.)).frame();
        panel.advance(1.);
        panel.frame();
        let last = "Reset metrics T";
        panel.focus("Edit kerning pairs");
        panel.key(egui::Key::Tab, egui::Modifiers::SHIFT);
        assert!(panel.focused("Linked glyph metrics"), "Shift+Tab visits the linked metrics section");
        panel.key(egui::Key::Tab, egui::Modifiers::SHIFT);
        // Both scrolls run their animations to the end.
        for _ in 0..30 {
            panel.advance(0.1);
            panel.frame();
        }
        assert!(panel.focused(last), "Shift+Tab from the next section reaches {last}");
        assert!(focused_shows_whole(&panel), "no clip cuts off focused {last}");
    }
}
