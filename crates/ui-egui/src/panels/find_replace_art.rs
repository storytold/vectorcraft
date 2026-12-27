//! Advanced Find & Replace Art panel: non-modal, dockable graphic search, selection refinement,
//! and bulk attribute replacement across the Document, Active Artboard, or Selection.
//!
//! Powered by the engine commands `art.find` (query/select) and `art.replace` (single-undo change).

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::text::{NumberField, TextField};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::cmd::wand::color_tolerance_max;

use crate::VectorcraftApp;
use crate::canvas::stroke_lengths;

/// The panel's id (`window.panel {panel: "findReplaceArt"}`).
pub const ID: &str = "findReplaceArt";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Select,
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScopeChoice {
    #[default]
    Document,
    Artboard,
    Selection,
}

impl ScopeChoice {
    const ALL: [Self; 3] = [Self::Document, Self::Artboard, Self::Selection];

    fn param(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Artboard => "artboard",
            Self::Selection => "selection",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Artboard => "Active Artboard",
            Self::Selection => "Selection",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectModeChoice {
    #[default]
    Replace,
    Add,
    Remove,
    Intersect,
}

impl SelectModeChoice {
    const ALL: [Self; 4] = [Self::Replace, Self::Add, Self::Remove, Self::Intersect];

    fn param(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Add => "add",
            Self::Remove => "remove",
            Self::Intersect => "intersect",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace Selection",
            Self::Add => "Add to Selection",
            Self::Remove => "Remove from Selection",
            Self::Intersect => "Intersect Selection",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchChoice {
    #[default]
    All,
    Any,
}

impl MatchChoice {
    const ALL: [Self; 2] = [Self::All, Self::Any];

    fn param(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All rules",
            Self::Any => "Any rule",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorSlot {
    #[default]
    Any,
    Fill,
    Stroke,
}

impl ColorSlot {
    const ALL: [Self; 3] = [Self::Any, Self::Fill, Self::Stroke];

    fn label(self) -> &'static str {
        match self {
            Self::Any => "Fills & Strokes",
            Self::Fill => "Fills",
            Self::Stroke => "Strokes",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplaceColorTarget {
    #[default]
    Both,
    Fill,
    Stroke,
}

impl ReplaceColorTarget {
    const ALL: [Self; 3] = [Self::Both, Self::Fill, Self::Stroke];

    fn param(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Fill => "fill",
            Self::Stroke => "stroke",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Both => "Fills & Strokes",
            Self::Fill => "Fills",
            Self::Stroke => "Strokes",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoveChoice {
    #[default]
    None,
    Objects,
    Fill,
    Stroke,
    Effects,
}

impl RemoveChoice {
    const ALL: [Self; 5] = [Self::None, Self::Objects, Self::Fill, Self::Stroke, Self::Effects];

    fn param(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Objects => "objects",
            Self::Fill => "fill",
            Self::Stroke => "stroke",
            Self::Effects => "effects",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::None => "Nothing",
            Self::Objects => "Matched Objects",
            Self::Fill => "Fill",
            Self::Stroke => "Stroke",
            Self::Effects => "Effects",
        }
    }
}

const OBJECT_TYPES: [(&str, &str); 13] = [
    ("any", "Any"),
    ("path", "Path"),
    ("openPath", "Open Path"),
    ("closedPath", "Closed Path"),
    ("strayPoint", "Stray Point"),
    ("compound", "Compound Path"),
    ("group", "Group"),
    ("clippingMask", "Clipping Mask"),
    ("text", "Text"),
    ("image", "Image"),
    ("symbol", "Symbol Instance"),
    ("blend", "Blend"),
    ("envelope", "Envelope"),
];

const FILL_TYPES: [(&str, &str); 5] = [("any", "Any"), ("none", "No Fill"), ("solid", "Solid"), ("gradient", "Gradient"), ("pattern", "Pattern")];

const STROKE_TYPES: [(&str, &str); 6] =
    [("any", "Any"), ("none", "No Stroke"), ("solid", "Solid"), ("gradient", "Gradient"), ("pattern", "Pattern"), ("dashed", "Dashed")];

/// UI state kept by the Advanced Find & Replace Art panel.
#[derive(Clone, Debug)]
pub struct FindReplaceArtUi {
    pub tab: Tab,
    pub scope: ScopeChoice,
    pub select_mode: SelectModeChoice,
    pub combinator: MatchChoice,
    pub hidden_layers: bool,
    pub locked_layers: bool,
    pub object_type: &'static str,
    pub fill_type: &'static str,
    pub stroke_type: &'static str,
    pub color_slot: ColorSlot,
    pub find_color: String,
    pub include_tints: bool,
    pub tolerance: f64,
    pub stroke_min: Option<f64>,
    pub stroke_max: Option<f64>,
    pub opacity_min: Option<f64>,
    pub opacity_max: Option<f64>,
    pub blend_mode: String,
    pub name: String,
    pub note: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    // Replace tab fields
    pub replace_color: String,
    pub replace_color_target: ReplaceColorTarget,
    pub replace_stroke_width: Option<f64>,
    pub replace_opacity: Option<f64>,
    pub replace_blend_mode: String,
    pub replace_name: String,
    pub replace_note: String,
    pub remove: RemoveChoice,
    // Last status feedback
    pub status: Option<(Tone, String)>,
}

impl Default for FindReplaceArtUi {
    fn default() -> Self {
        Self {
            tab: Tab::Select,
            scope: ScopeChoice::Document,
            select_mode: SelectModeChoice::Replace,
            combinator: MatchChoice::All,
            hidden_layers: false,
            locked_layers: false,
            object_type: "any",
            fill_type: "any",
            stroke_type: "any",
            color_slot: ColorSlot::Any,
            find_color: String::new(),
            include_tints: true,
            tolerance: 0.0,
            stroke_min: None,
            stroke_max: None,
            opacity_min: None,
            opacity_max: None,
            blend_mode: String::new(),
            name: String::new(),
            note: String::new(),
            case_sensitive: false,
            whole_word: false,
            replace_color: String::new(),
            replace_color_target: ReplaceColorTarget::Both,
            replace_stroke_width: None,
            replace_opacity: None,
            replace_blend_mode: String::new(),
            replace_name: String::new(),
            replace_note: String::new(),
            remove: RemoveChoice::None,
            status: None,
        }
    }
}

impl FindReplaceArtUi {
    /// Clears all search criteria and replace fields while preserving tab and scope.
    pub fn clear(&mut self) {
        let (tab, scope, select_mode) = (self.tab, self.scope, self.select_mode);
        *self = Self { tab, scope, select_mode, ..Default::default() };
    }

    /// Builds the `art.find` / `art.replace` filter object from the panel's fields.
    pub fn filter_params(&self, artboard: usize) -> Value {
        let mut map = Map::new();
        map.insert("scope".into(), json!(self.scope.param()));
        if self.scope == ScopeChoice::Artboard {
            map.insert("artboard".into(), json!(artboard));
        }
        map.insert("match".into(), json!(self.combinator.param()));
        map.insert("hiddenLayers".into(), json!(self.hidden_layers));
        map.insert("lockedLayers".into(), json!(self.locked_layers));
        map.insert("includeTints".into(), json!(self.include_tints));
        if self.tolerance > 0.0 {
            map.insert("tolerance".into(), json!(self.tolerance));
        }
        if self.object_type != "any" {
            map.insert("objectType".into(), json!(self.object_type));
        }
        if self.fill_type != "any" {
            map.insert("fillType".into(), json!(self.fill_type));
        }
        if self.stroke_type != "any" {
            map.insert("strokeType".into(), json!(self.stroke_type));
        }
        let color = self.find_color.trim();
        if !color.is_empty() {
            let key = match self.color_slot {
                ColorSlot::Any => "anyColor",
                ColorSlot::Fill => "fillColor",
                ColorSlot::Stroke => "strokeColor",
            };
            map.insert(key.into(), json!(color));
        }
        if let Some(v) = self.stroke_min {
            map.insert("strokeMin".into(), json!(v));
        }
        if let Some(v) = self.stroke_max {
            map.insert("strokeMax".into(), json!(v));
        }
        if let Some(v) = self.opacity_min {
            map.insert("opacityMin".into(), json!(v));
        }
        if let Some(v) = self.opacity_max {
            map.insert("opacityMax".into(), json!(v));
        }
        if !self.blend_mode.is_empty() {
            map.insert("blendMode".into(), json!(self.blend_mode));
        }
        if !self.name.trim().is_empty() {
            map.insert("name".into(), json!(self.name.trim()));
        }
        if !self.note.trim().is_empty() {
            map.insert("note".into(), json!(self.note.trim()));
        }
        if self.case_sensitive {
            map.insert("caseSensitive".into(), json!(true));
        }
        if self.whole_word {
            map.insert("wholeWord".into(), json!(true));
        }
        Value::Object(map)
    }

    /// Builds `art.replace` params combining filter fields and replacement fields.
    pub fn replace_params(&self, artboard: usize) -> Value {
        let mut params = self.filter_params(artboard);
        let Some(map) = params.as_object_mut() else { return params };
        let color = self.replace_color.trim();
        if !color.is_empty() {
            map.insert("replaceColor".into(), json!(color));
            map.insert("colorTarget".into(), json!(self.replace_color_target.param()));
        }
        if let Some(w) = self.replace_stroke_width {
            map.insert("replaceStrokeWidth".into(), json!(w));
        }
        if let Some(o) = self.replace_opacity {
            map.insert("replaceOpacity".into(), json!(o));
        }
        if !self.replace_blend_mode.is_empty() {
            map.insert("replaceBlendMode".into(), json!(self.replace_blend_mode));
        }
        if !self.replace_name.is_empty() {
            map.insert("replaceName".into(), json!(self.replace_name));
        }
        if !self.replace_note.is_empty() {
            map.insert("replaceNote".into(), json!(self.replace_note));
        }
        if self.remove != RemoveChoice::None {
            map.insert("remove".into(), json!(self.remove.param()));
        }
        params
    }

    fn has_replace_action(&self) -> bool {
        !self.replace_color.trim().is_empty()
            || self.replace_stroke_width.is_some()
            || self.replace_opacity.is_some()
            || !self.replace_blend_mode.is_empty()
            || !self.replace_name.is_empty()
            || !self.replace_note.is_empty()
            || self.remove != RemoveChoice::None
    }
}

/// Populates the panel's filter criteria from the first selected object.
fn load_from_selection(app: &mut VectorcraftApp) {
    let Some(st) = app.session.active() else { return };
    let Some(first_id) = st.selection.objects.first().copied() else { return };
    let Some(node) = st.doc.node(first_id) else { return };
    let (fill, stroke, width) = match &node.kind {
        NodeKind::Text(t) => t
            .runs
            .first()
            .map(|r| (r.style.fill.clone(), r.style.stroke.clone(), r.style.stroke_width))
            .unwrap_or_else(|| (vectorcraft_doc::CharStyle::default().fill, vectorcraft_color::Paint::None, 0.0)),
        _ => (node.appearance.fill_paint(), node.appearance.stroke_paint(), node.appearance.stroke_width()),
    };
    let ui = &mut app.ui.find_replace_art_panel;
    if let Some(c) = fill.color() {
        ui.color_slot = ColorSlot::Fill;
        ui.find_color = c.to_hex();
    } else if let Some(c) = stroke.color() {
        ui.color_slot = ColorSlot::Stroke;
        ui.find_color = c.to_hex();
    } else {
        ui.find_color.clear();
    }
    if !stroke.is_none() {
        ui.stroke_min = Some(width);
        ui.stroke_max = Some(width);
    } else {
        ui.stroke_min = None;
        ui.stroke_max = None;
    }
    let opacity_pct = (node.opacity as f64 * 100.0).round();
    ui.opacity_min = Some(opacity_pct);
    ui.opacity_max = Some(opacity_pct);
    ui.blend_mode = node.blend.label().to_string();
    ui.object_type = match &node.kind {
        NodeKind::Path { clipping: true, .. } => "clippingMask",
        NodeKind::Path { guide: false, .. } => "path",
        NodeKind::Compound { .. } => "compound",
        NodeKind::Group { .. } => "group",
        NodeKind::Text(_) => "text",
        NodeKind::Image(_) => "image",
        NodeKind::SymbolInstance { .. } => "symbol",
        NodeKind::Blend { .. } => "blend",
        NodeKind::Envelope { .. } => "envelope",
        _ => "any",
    };
    ui.status = None;
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        super::empty_state(ui, "search", tl!("No document"), tl!("Open a document to search and replace art attributes."));
        return;
    }
    let active_artboard = app.view().map_or(0, |v| v.artboard);
    let has_selection = app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    let color_max = color_tolerance_max(app.session.active().map(|d| d.doc.color_mode).unwrap_or_default());
    let lengths = stroke_lengths(app);

    let mut do_from_selection = false;
    let mut do_clear = false;
    let mut do_select = false;
    let mut do_replace = false;

    {
        let state = &mut app.ui.find_replace_art_panel;
        let tabs = [Entry::new(Tab::Select, tl!("Select")), Entry::new(Tab::Replace, tl!("Replace"))];
        Segmented::new(tl!("Mode"), Bind::bound(&mut state.tab), &tabs).show(ui);

        Divider::horizontal().show(ui);

        let scopes: Vec<Entry<ScopeChoice>> = ScopeChoice::ALL.into_iter().map(|s| Entry::new(s, tl!(s.label()))).collect();
        Field::new(tl!("Scope:")).show(ui, |ui, _| {
            Select::new(tl!("Scope:"), Bind::bound(&mut state.scope), &scopes).id_salt("fra-scope").show(ui);
        });

        let matches: Vec<Entry<MatchChoice>> = MatchChoice::ALL.into_iter().map(|m| Entry::new(m, tl!(m.label()))).collect();
        Field::new(tl!("Match:")).show(ui, |ui, _| {
            Select::new(tl!("Match:"), Bind::bound(&mut state.combinator), &matches).id_salt("fra-match").show(ui);
        });

        Row::new().wrap(true).show(ui, |ui, _| {
            if Button::new(tl!("From Selection")).enabled(has_selection).show(ui).clicked() {
                do_from_selection = true;
            }
            if Button::new(tl!("Clear")).show(ui).clicked() {
                do_clear = true;
            }
        });

        Divider::horizontal().show(ui);

        // Object type & paint kinds
        let obj_entries: Vec<Entry<&'static str>> = OBJECT_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
        Field::new(tl!("Object:")).show(ui, |ui, _| {
            Select::new(tl!("Object:"), Bind::bound(&mut state.object_type), &obj_entries).id_salt("fra-object").show(ui);
        });

        let fill_entries: Vec<Entry<&'static str>> = FILL_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
        Field::new(tl!("Fill Type:")).show(ui, |ui, _| {
            Select::new(tl!("Fill Type:"), Bind::bound(&mut state.fill_type), &fill_entries).id_salt("fra-fill-type").show(ui);
        });

        let stroke_entries: Vec<Entry<&'static str>> = STROKE_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
        Field::new(tl!("Stroke Type:")).show(ui, |ui, _| {
            Select::new(tl!("Stroke Type:"), Bind::bound(&mut state.stroke_type), &stroke_entries).id_salt("fra-stroke-type").show(ui);
        });

        // Color filter
        let slot_entries: Vec<Entry<ColorSlot>> = ColorSlot::ALL.into_iter().map(|s| Entry::new(s, tl!(s.label()))).collect();
        Field::new(tl!("Color In:")).show(ui, |ui, _| {
            Select::new(tl!("Color In:"), Bind::bound(&mut state.color_slot), &slot_entries).id_salt("fra-color-slot").show(ui);
        });
        Field::new(tl!("Color:")).show(ui, |ui, _| {
            TextField::new(tl!("Color:"), Bind::bound(&mut state.find_color)).placeholder("#rrggbb or none").id_salt("fra-find-color").show(ui);
        });
        Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
            Checkbox::new(Bind::bound(&mut state.include_tints)).label(tl!("Include Tints")).id_salt("fra-tints").show(ui);
            Field::new(tl!("Tolerance:")).id_salt("fra-tol").show(ui, |ui, _| {
                if let Some(v) = NumberField::new(tl!("Tolerance:"), Bind::given(Some(state.tolerance)))
                    .id_salt("fra-tol-num")
                    .range(0.0..=color_max)
                    .show(ui)
                    .value()
                    .copied()
                    .flatten()
                {
                    state.tolerance = v;
                }
            });
        });

        // Stroke width & Opacity ranges
        Row::new().wrap(true).show(ui, |ui, _| {
            Field::new(tl!("Stroke Min:")).id_salt("fra-sw-min").show(ui, |ui, _| {
                NumberField::length(tl!("Stroke Min:"), Bind::bound(&mut state.stroke_min), lengths)
                    .id_salt("fra-sw-min-num")
                    .range(0.0..=1000.0)
                    .show(ui);
            });
            Field::new(tl!("Max:")).id_salt("fra-sw-max").show(ui, |ui, _| {
                NumberField::length(tl!("Max:"), Bind::bound(&mut state.stroke_max), lengths).id_salt("fra-sw-max-num").range(0.0..=1000.0).show(ui);
            });
        });
        Row::new().wrap(true).show(ui, |ui, _| {
            Field::new(tl!("Opacity Min:")).id_salt("fra-op-min").show(ui, |ui, _| {
                NumberField::new(tl!("Opacity Min:"), Bind::bound(&mut state.opacity_min))
                    .id_salt("fra-op-min-num")
                    .range(0.0..=100.0)
                    .unit("%")
                    .show(ui);
            });
            Field::new(tl!("Max:")).id_salt("fra-op-max").show(ui, |ui, _| {
                NumberField::new(tl!("Max:"), Bind::bound(&mut state.opacity_max)).id_salt("fra-op-max-num").range(0.0..=100.0).unit("%").show(ui);
            });
        });

        let mut blend_entries = vec![Entry::new(String::new(), tl!("Any"))];
        blend_entries.extend(BlendMode::ALL.into_iter().map(|b| Entry::new(b.label().to_string(), tl!(b.label()))));
        Field::new(tl!("Blend Mode:")).show(ui, |ui, _| {
            Select::new(tl!("Blend Mode:"), Bind::bound(&mut state.blend_mode), &blend_entries).id_salt("fra-blend").show(ui);
        });

        Field::new(tl!("Name:")).show(ui, |ui, _| {
            TextField::new(tl!("Name:"), Bind::bound(&mut state.name)).id_salt("fra-name").show(ui);
        });
        Field::new(tl!("Note:")).show(ui, |ui, _| {
            TextField::new(tl!("Note:"), Bind::bound(&mut state.note)).id_salt("fra-note").show(ui);
        });
        Row::new().wrap(true).show(ui, |ui, _| {
            Checkbox::new(Bind::bound(&mut state.hidden_layers)).label(tl!("Hidden Layers")).id_salt("fra-hidden").show(ui);
            Checkbox::new(Bind::bound(&mut state.locked_layers)).label(tl!("Locked Layers")).id_salt("fra-locked").show(ui);
        });
    }

    if do_from_selection {
        load_from_selection(app);
    }
    if do_clear {
        app.ui.find_replace_art_panel.clear();
    }

    // Live match count via non-mutating preview query.
    let mut preview_params = app.ui.find_replace_art_panel.filter_params(active_artboard);
    if let Some(m) = preview_params.as_object_mut() {
        m.insert("mode".into(), json!("preview"));
    }
    let preview = app.session.execute("art.find", &preview_params);

    Divider::horizontal().show(ui);

    match &preview {
        Ok(v) => {
            let count = v["count"].as_u64().unwrap_or(0);
            let label = match count {
                0 => tl!("No matching objects").to_string(),
                1 => tl!("1 object matches").to_string(),
                n => format!("{n} objects match"),
            };
            Text::new(label).shade(Shade::Muted).show(ui);
        }
        Err(err) => {
            Notice::new(Tone::Bad, err.to_string()).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
    }

    let tab = app.ui.find_replace_art_panel.tab;
    match tab {
        Tab::Select => {
            let modes: Vec<Entry<SelectModeChoice>> = SelectModeChoice::ALL.into_iter().map(|m| Entry::new(m, tl!(m.label()))).collect();
            let state = &mut app.ui.find_replace_art_panel;
            Field::new(tl!("Action:")).show(ui, |ui, _| {
                Select::new(tl!("Action:"), Bind::bound(&mut state.select_mode), &modes).id_salt("fra-sel-mode").show(ui);
            });
            if Button::new(tl!("Select Matches")).enabled(preview.is_ok()).show(ui).clicked() {
                do_select = true;
            }
        }
        Tab::Replace => {
            let state = &mut app.ui.find_replace_art_panel;
            let targets: Vec<Entry<ReplaceColorTarget>> = ReplaceColorTarget::ALL.into_iter().map(|t| Entry::new(t, tl!(t.label()))).collect();
            Field::new(tl!("Apply To:")).show(ui, |ui, _| {
                Select::new(tl!("Apply To:"), Bind::bound(&mut state.replace_color_target), &targets).id_salt("fra-rep-target").show(ui);
            });
            Field::new(tl!("New Color:")).show(ui, |ui, _| {
                TextField::new(tl!("New Color:"), Bind::bound(&mut state.replace_color))
                    .placeholder("#rrggbb or none")
                    .id_salt("fra-rep-color")
                    .show(ui);
            });
            Field::new(tl!("Stroke Width:")).show(ui, |ui, _| {
                NumberField::length(tl!("Stroke Width:"), Bind::bound(&mut state.replace_stroke_width), lengths)
                    .id_salt("fra-rep-sw")
                    .range(0.0..=1000.0)
                    .show(ui);
            });
            Field::new(tl!("Opacity:")).show(ui, |ui, _| {
                NumberField::new(tl!("Opacity:"), Bind::bound(&mut state.replace_opacity))
                    .id_salt("fra-rep-op")
                    .range(0.0..=100.0)
                    .unit("%")
                    .show(ui);
            });
            let mut blend_entries = vec![Entry::new(String::new(), tl!("No Change"))];
            blend_entries.extend(BlendMode::ALL.into_iter().map(|b| Entry::new(b.label().to_string(), tl!(b.label()))));
            Field::new(tl!("Blend Mode:")).show(ui, |ui, _| {
                Select::new(tl!("Blend Mode:"), Bind::bound(&mut state.replace_blend_mode), &blend_entries).id_salt("fra-rep-blend").show(ui);
            });
            let removes: Vec<Entry<RemoveChoice>> = RemoveChoice::ALL.into_iter().map(|r| Entry::new(r, tl!(r.label()))).collect();
            Field::new(tl!("Remove:")).show(ui, |ui, _| {
                Select::new(tl!("Remove:"), Bind::bound(&mut state.remove), &removes).id_salt("fra-rep-remove").show(ui);
            });
            let can_replace = preview.is_ok() && state.has_replace_action();
            if Button::new(tl!("Replace All")).enabled(can_replace).show(ui).clicked() {
                do_replace = true;
            }
        }
    }

    if do_select {
        let mut params = app.ui.find_replace_art_panel.filter_params(active_artboard);
        if let Some(m) = params.as_object_mut() {
            m.insert("mode".into(), json!(app.ui.find_replace_art_panel.select_mode.param()));
        }
        match app.run("art.find", params) {
            Ok(v) => {
                let n = v["count"].as_u64().unwrap_or(0);
                app.ui.find_replace_art_panel.status = Some((Tone::Neutral, format!("Selected {n} object(s).")));
            }
            Err(err) => {
                app.ui.find_replace_art_panel.status = Some((Tone::Bad, err));
            }
        }
    }

    if do_replace {
        let params = app.ui.find_replace_art_panel.replace_params(active_artboard);
        match app.run("art.replace", params) {
            Ok(v) => {
                let changed = v["changed"].as_u64().unwrap_or(0);
                let locked = v["notChanged"]["locked"].as_u64().unwrap_or(0);
                let hidden = v["notChanged"]["hidden"].as_u64().unwrap_or(0);
                let msg = if locked > 0 || hidden > 0 {
                    format!("Updated {changed} object(s); skipped {locked} locked, {hidden} hidden.")
                } else {
                    format!("Updated {changed} object(s).")
                };
                app.ui.find_replace_art_panel.status = Some((Tone::Neutral, msg));
            }
            Err(err) => {
                app.ui.find_replace_art_panel.status = Some((Tone::Bad, err));
            }
        }
    }

    if let Some((tone, msg)) = app.ui.find_replace_art_panel.status.clone() {
        Notice::new(tone, msg).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    fn sample_app() -> VectorcraftApp {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [a], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [a], "weight": 2.0})).unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 60, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [b], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [b], "weight": 6.0})).unwrap();
        let c = s.execute("shape.ellipse", &json!({"x": 120, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [c], "color": "#0000ff"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [c], "none": true})).unwrap();
        VectorcraftApp::new(s, Default::default())
    }

    #[test]
    fn panel_opens_and_shows_live_match_count() {
        let app = sample_app();
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("Select"), 1);
        assert_eq!(panel.count_named("Replace"), 1);
        assert_eq!(panel.count_named("3 objects match"), 1);
    }

    #[test]
    fn filter_and_replace_params_and_from_selection() {
        let mut app = sample_app();
        let first_id = app.session.active().unwrap().doc.selectable_art()[0];
        app.session.execute("select.set", &json!({"ids": [first_id.0]})).unwrap();
        load_from_selection(&mut app);
        assert_eq!(app.ui.find_replace_art_panel.find_color, "#ff0000");
        assert_eq!(app.ui.find_replace_art_panel.stroke_min, Some(2.0));
        assert_eq!(app.ui.find_replace_art_panel.object_type, "path");

        app.ui.find_replace_art_panel.stroke_min = Some(1.0);
        app.ui.find_replace_art_panel.stroke_max = Some(3.0);
        let found = app.session.execute("art.find", &app.ui.find_replace_art_panel.filter_params(0)).unwrap();
        assert_eq!(found["count"], json!(1));

        app.ui.find_replace_art_panel.replace_color = "#00ff00".into();
        app.ui.find_replace_art_panel.replace_color_target = ReplaceColorTarget::Fill;
        let replaced = app.run("art.replace", app.ui.find_replace_art_panel.replace_params(0)).unwrap();
        assert_eq!(replaced["changed"], json!(1));
    }
}
