//! Shortcut Halo: a configurable, low-obstruction radial shortcut overlay with real VectorCraft
//! tool/menu icons, natural color-wheel highlight borders, eased dashed connector snapping, outer
//! sub-folder fans with dashed leader lines, and a floating **Shortcut Halo Settings** panel with
//! an interactive mini Halo editor.

use std::f32::consts::TAU;

use craft::behavior::{IconId, Mixed};
use craft::keymap::CommandRef;
use craft::ui::contract::{Bind, Entry, Show};
use craft::ui::display::{Divider, Icon};
use craft::ui::pickers::Select;
use craft::ui::primitives::{IconSpec, has_icon};
use craft::ui::style::DataColor;
use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::custom_toolbars::{icons as cmd_icons, items as cmd_items};
use crate::i18n::fmt as i18n_fmt;
use crate::icons::ToolIcons;

/// Command id that toggles or opens Shortcut Halo at the cursor (unassigned by default).
pub const CMD_OPEN: &str = "ui.shortcutHalo";
/// Command id that toggles the **Shortcut Halo Settings** panel.
pub const CMD_SETTINGS: &str = "ui.shortcutHalo.settings";
/// Dockable panel id (`window.panel {panel: "shortcutHaloSettings"}`).
pub const PANEL_ID: &str = "shortcutHaloSettings";

/// Fixed natural color-wheel hues (users cannot edit colors directly).
const WHEEL_COLORS: [Color32; 10] = [
    Color32::from_rgb(0xf2, 0x9e, 0x5e), // Nectarine
    Color32::from_rgb(0xd4, 0xa6, 0x44), // Saffron
    Color32::from_rgb(0x6b, 0xb8, 0x5c), // Willow
    Color32::from_rgb(0x2f, 0xa5, 0x7f), // Emerald
    Color32::from_rgb(0x31, 0xa5, 0xa8), // Lagoon
    Color32::from_rgb(0x2d, 0x8f, 0xc4), // Bluebird
    Color32::from_rgb(0x87, 0x63, 0x8f), // Pansy
    Color32::from_rgb(0xa6, 0x7b, 0x91), // Thistle
    Color32::from_rgb(0xe4, 0x7b, 0x78), // Smoothie
    Color32::from_rgb(0xd4, 0x90, 0x42), // Goldrush
];

/// Center cancel `×` hover accent (Smoothie).
const HUB_HOVER_COLOR: Color32 = Color32::from_rgb(0xe4, 0x7b, 0x78);

/// Maximum items inside a single sub-folder fan.
const MAX_FOLDER_ITEMS: usize = 7;
/// Maximum profiles saved in preferences.
const MAX_PROFILES: usize = 24;

/// Curated quick-pick icon registration list for Shortcut Halo.
const QUICK_COMMANDS: &[(&str, &str)] = &[
    ("tool:pen", "Pen Tool"),
    ("tool:selection", "Selection"),
    ("tool:directSelection", "Direct Selection"),
    ("tool:rectangle", "Rectangle"),
    ("tool:type", "Type Tool"),
    ("tool:shapeBuilder", "Shape Builder"),
    ("object.align {\"horizontal\":\"center\"}", "Align Center"),
    ("object.group", "Group"),
    ("object.ungroup", "Ungroup"),
    ("object.pathfinder.unite", "Pathfinder Unite"),
    ("object.path.outlineStroke", "Outline Stroke"),
    ("paint.swap", "Swap Fill/Stroke"),
    ("art.replace", "Find & Replace Art"),
    ("panel:layers", "Layers Panel"),
    ("view.smartGuides", "Smart Guides"),
    ("view.fitAll", "Fit Artboard"),
    ("file.exportForScreens", "Export for Screens"),
    ("file.export.svg", "Export SVG"),
    ("edit.undo", "Undo"),
    ("edit.redo", "Redo"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HaloSize {
    Micro,
    Compact,
    #[default]
    Standard,
    Large,
}

impl HaloSize {
    fn metrics(self) -> Metrics {
        match self {
            HaloSize::Micro => Metrics { orbit: 52.0, node_r: 14.0, hub_r: 10.0, icon_side: 14.0 },
            HaloSize::Compact => Metrics { orbit: 65.0, node_r: 17.0, hub_r: 12.0, icon_side: 17.0 },
            HaloSize::Standard => Metrics { orbit: 78.0, node_r: 19.0, hub_r: 13.0, icon_side: 19.0 },
            HaloSize::Large => Metrics { orbit: 91.5, node_r: 21.0, hub_r: 14.0, icon_side: 21.0 },
        }
    }

    fn label(self) -> &'static str {
        match self {
            HaloSize::Micro => "Micro",
            HaloSize::Compact => "Compact",
            HaloSize::Standard => "Standard",
            HaloSize::Large => "Large",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Metrics {
    orbit: f32,
    node_r: f32,
    hub_r: f32,
    icon_side: f32,
}

/// 100 built-in VectorCraft icons available in the folder **Change Icon** picker.
const FOLDER_ICON_CHOICES: [(&str, &str); 100] = [
    ("dc-folder", "Folder"),
    ("dc-actions", "Actions"),
    ("dc-align", "Align"),
    ("dc-anchor", "Anchor"),
    ("dc-appearance", "Appearance"),
    ("dc-arc", "Arc"),
    ("dc-artboard", "Artboard"),
    ("dc-artboards", "Artboards"),
    ("dc-blend", "Blend"),
    ("dc-blob-brush", "Blob Brush"),
    ("dc-clipping-mask", "Clipping Mask"),
    ("dc-color-guide", "Color Guide"),
    ("dc-contour", "Contour"),
    ("dc-corner-tool", "Corner Tool"),
    ("dc-cube", "3D Cube"),
    ("dc-curvature", "Curvature"),
    ("dc-dimension", "Dimension"),
    ("dc-ellipse", "Ellipse"),
    ("dc-eraser", "Eraser"),
    ("dc-export-for-screens", "Export Screens"),
    ("dc-export-selection", "Export Selection"),
    ("dc-filter", "Filter"),
    ("dc-find-replace-art", "Find & Replace"),
    ("dc-fit-artboard", "Fit Artboard"),
    ("dc-flare", "Flare"),
    ("dc-fonts-panel", "Fonts"),
    ("dc-free-transform", "Free Transform"),
    ("dc-fx", "Effects"),
    ("dc-gamut", "Gamut"),
    ("dc-glyphs-panel", "Glyphs"),
    ("dc-gradient", "Gradient"),
    ("dc-grad-linear", "Linear Gradient"),
    ("dc-grad-radial", "Radial Gradient"),
    ("dc-grad-freeform", "Freeform Gradient"),
    ("dc-graph-area", "Area Graph"),
    ("dc-graph-bar", "Bar Graph"),
    ("dc-graph-column", "Column Graph"),
    ("dc-graph-line", "Line Graph"),
    ("dc-graph-pie", "Pie Graph"),
    ("dc-graph-radar", "Radar Graph"),
    ("dc-graph-scatter", "Scatter Graph"),
    ("dc-graph-stacked-bar", "Stacked Bar"),
    ("dc-graphic-styles", "Graphic Styles"),
    ("dc-grid-view", "Grid View"),
    ("dc-group", "Group"),
    ("dc-group-select", "Group Select"),
    ("dc-hand", "Hand"),
    ("dc-help", "Help"),
    ("dc-image-trace-expand", "Image Trace"),
    ("dc-isolate", "Isolate"),
    ("dc-join", "Join"),
    ("dc-knife", "Knife"),
    ("dc-lasso", "Lasso"),
    ("dc-lasso-enclosing", "Enclosing Lasso"),
    ("dc-lasso-polygonal", "Polygonal Lasso"),
    ("dc-line", "Line"),
    ("dc-line-cut", "Line Cut"),
    ("dc-list-view", "List View"),
    ("dc-live-bucket", "Live Bucket"),
    ("dc-live-select", "Live Select"),
    ("dc-magic-wand", "Magic Wand"),
    ("dc-measure", "Measure"),
    ("dc-merge-colors", "Merge Colors"),
    ("dc-mesh", "Mesh"),
    ("dc-mirror-cut", "Mirror Cut"),
    ("dc-navigator", "Navigator"),
    ("dc-new-fill", "New Fill"),
    ("dc-new-stroke", "New Stroke"),
    ("dc-new-sublayer", "New Sublayer"),
    ("dc-offset-path", "Offset Path"),
    ("dc-options", "Options"),
    ("dc-paintbrush", "Paintbrush"),
    ("dc-paint-bucket", "Paint Bucket"),
    ("dc-para-bullets", "Bullets"),
    ("dc-para-center", "Align Center"),
    ("dc-para-left", "Align Left"),
    ("dc-para-numbers", "Numbered List"),
    ("dc-para-right", "Align Right"),
    ("dc-path-eraser", "Path Eraser"),
    ("dc-pathfinder", "Pathfinder"),
    ("dc-pattern-panel", "Patterns"),
    ("dc-pen", "Pen"),
    ("dc-pencil", "Pencil"),
    ("dc-perspective", "Perspective"),
    ("dc-pf-crop", "Crop"),
    ("dc-pf-divide", "Divide"),
    ("dc-pf-exclude", "Exclude"),
    ("dc-pf-intersect", "Intersect"),
    ("dc-pf-merge", "Merge"),
    ("dc-pf-minus-front", "Minus Front"),
    ("dc-pf-outline", "Outline"),
    ("dc-pf-trim", "Trim"),
    ("dc-pf-unite", "Unite"),
    ("dc-polar-grid", "Polar Grid"),
    ("dc-polygon", "Polygon"),
    ("dc-pucker", "Pucker"),
    ("dc-puppet", "Puppet Warp"),
    ("dc-rect", "Rectangle"),
    ("dc-rect-grid", "Rectangular Grid"),
    ("dc-reflect", "Reflect"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HaloFolder {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub items: Vec<HaloSlot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HaloSlot {
    pub label: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub color_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<HaloFolder>,
}

impl HaloSlot {
    fn action(command: &str, label: &str, color_index: usize) -> Self {
        Self { label: label.to_owned(), command: command.to_owned(), color_index, folder: None }
    }

    fn folder(name: &str, color_index: usize, items: Vec<HaloSlot>) -> Self {
        Self { label: name.to_owned(), command: String::new(), color_index, folder: Some(HaloFolder { name: name.to_owned(), icon: None, items }) }
    }

    fn empty(color_index: usize) -> Self {
        Self { label: "Empty".to_owned(), command: String::new(), color_index, folder: None }
    }

    fn is_empty(&self) -> bool {
        self.folder.is_none() && self.command.trim().is_empty()
    }

    fn color(&self) -> Color32 {
        WHEEL_COLORS[self.color_index % WHEEL_COLORS.len()]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HaloProfile {
    pub name: String,
    #[serde(default)]
    pub size: HaloSize,
    #[serde(default = "default_opacity")]
    pub icon_opacity: u8,
    #[serde(default = "default_true")]
    pub flick_to_fire: bool,
    #[serde(default)]
    pub always_show_labels: bool,
    /// Number of root slots shown on the ring (6, 8, or 12). Stored separately so lowering it preserves hidden slots.
    #[serde(default)]
    pub visible_slots: usize,
    #[serde(default)]
    pub slots: Vec<HaloSlot>,
}

fn default_opacity() -> u8 {
    78
}

fn default_true() -> bool {
    true
}

fn normalize_slot_count(count: usize) -> usize {
    match count {
        0..=6 => 6,
        7..=10 => 8,
        _ => 12,
    }
}

impl HaloProfile {
    fn default_vector_craft() -> Self {
        Self {
            name: "Vector Craft".to_owned(),
            size: HaloSize::Standard,
            icon_opacity: default_opacity(),
            flick_to_fire: true,
            always_show_labels: false,
            visible_slots: 8,
            slots: vec![
                HaloSlot::action("tool:pen", "Pen", 0),                                     // Nectarine
                HaloSlot::action("object.align {\"horizontal\":\"center\"}", "Align C", 2), // Willow
                HaloSlot::folder(
                    "Modify",
                    4, // Lagoon
                    vec![
                        HaloSlot::action("object.pathfinder.unite", "Unite", 4),
                        HaloSlot::action("object.group", "Group", 5),
                        HaloSlot::action("object.path.outlineStroke", "Outline", 0),
                        HaloSlot::action("object.align {\"horizontal\":\"center\"}", "Align C", 2),
                        HaloSlot::action("paint.swap", "Swap", 8),
                    ],
                ),
                HaloSlot::action("object.group", "Group", 5),                   // Bluebird
                HaloSlot::action("panel:advancedSearchReplace", "Find Art", 6), // Pansy
                HaloSlot::action("view.smartGuides", "Guides", 7),              // Thistle
                HaloSlot::action("file.exportForScreens", "Export", 8),         // Smoothie
                HaloSlot::action("panel:layers", "Layers", 9),                  // Goldrush
            ],
        }
    }

    fn visible_count(&self) -> usize {
        let count = if self.visible_slots == 0 { normalize_slot_count(self.slots.len()) } else { normalize_slot_count(self.visible_slots) };
        count.min(self.slots.len())
    }

    fn set_slot_count(&mut self, count: usize) {
        let count = match count {
            6 => 6,
            12 => 12,
            _ => 8,
        };
        while self.slots.len() < count {
            let idx = self.slots.len();
            self.slots.push(HaloSlot::empty(idx % WHEEL_COLORS.len()));
        }
        self.visible_slots = count;
    }
}

/// Persisted configuration stored on [`crate::state::UiState::shortcut_halo`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutHaloConfig {
    #[serde(default)]
    pub active_profile: usize,
    #[serde(default)]
    pub profiles: Vec<HaloProfile>,
}

fn parse_slot(v: &Value, fallback_color: usize) -> Option<HaloSlot> {
    let obj = v.as_object()?;
    let command = obj.get("command").and_then(Value::as_str).unwrap_or_default().to_owned();
    let color_index = obj.get("colorIndex").and_then(Value::as_u64).map_or(fallback_color, |n| n as usize % WHEEL_COLORS.len());
    let raw_label = obj.get("label").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let folder = obj.get("folder").and_then(Value::as_object).map(|fobj| {
        let name = fobj.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).or(raw_label).unwrap_or("Folder").to_owned();
        let icon = fobj.get("icon").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned);
        let items = fobj
            .get("items")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(i, item)| parse_slot(item, i % WHEEL_COLORS.len()).unwrap_or_else(|| HaloSlot::empty(i % WHEEL_COLORS.len())))
                    .collect()
            })
            .unwrap_or_default();
        HaloFolder { name, icon, items }
    });
    let mut slot = HaloSlot { label: String::new(), command, color_index, folder };
    slot.label = match raw_label {
        Some(label) => label.to_owned(),
        None => fallback_slot_label(&slot),
    };
    Some(slot)
}

fn parse_profile(v: &Value) -> Option<HaloProfile> {
    let obj = v.as_object()?;
    let name = obj.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Halo Profile").to_owned();
    let size = obj.get("size").and_then(|s| serde_json::from_value::<HaloSize>(s.clone()).ok()).unwrap_or_default();
    let icon_opacity = obj.get("iconOpacity").and_then(Value::as_u64).map_or_else(default_opacity, |n| n.clamp(45, 100) as u8);
    let flick_to_fire = obj.get("flickToFire").and_then(Value::as_bool).unwrap_or(true);
    let always_show_labels = obj.get("alwaysShowLabels").and_then(Value::as_bool).unwrap_or(false);
    let visible_slots = obj.get("visibleSlots").and_then(Value::as_u64).unwrap_or(0) as usize;
    let slots = obj
        .get("slots")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .map(|(i, s)| parse_slot(s, i % WHEEL_COLORS.len()).unwrap_or_else(|| HaloSlot::empty(i % WHEEL_COLORS.len())))
                .collect()
        })
        .unwrap_or_default();
    Some(HaloProfile { name, size, icon_opacity, flick_to_fire, always_show_labels, visible_slots, slots })
}

impl<'de> Deserialize<'de> for ShortcutHaloConfig {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        let Some(obj) = raw.as_object() else {
            return Ok(Self::default());
        };
        let active_profile = obj.get("activeProfile").and_then(Value::as_u64).unwrap_or(0) as usize;
        let profiles =
            obj.get("profiles").and_then(Value::as_array).map(|arr| arr.iter().filter_map(parse_profile).collect::<Vec<_>>()).unwrap_or_default();
        let mut cfg = Self { active_profile, profiles };
        cfg.sanitize();
        Ok(cfg)
    }
}

impl Default for ShortcutHaloConfig {
    fn default() -> Self {
        Self { active_profile: 0, profiles: vec![HaloProfile::default_vector_craft()] }
    }
}

impl ShortcutHaloConfig {
    pub fn sanitize(&mut self) {
        if self.profiles.is_empty() {
            *self = Self::default();
            return;
        }
        self.profiles.truncate(MAX_PROFILES);
        for p in &mut self.profiles {
            p.icon_opacity = p.icon_opacity.clamp(45, 100);
            if p.name.trim().is_empty() {
                p.name = "Halo Profile".to_owned();
            }
            let desired = if p.visible_slots == 0 { normalize_slot_count(p.slots.len()) } else { normalize_slot_count(p.visible_slots) };
            p.set_slot_count(desired);
            p.slots.truncate(12);
            for slot in &mut p.slots {
                slot.color_index %= WHEEL_COLORS.len();
                if let Some(f) = slot.folder.as_mut() {
                    f.items.truncate(MAX_FOLDER_ITEMS);
                    for item in &mut f.items {
                        item.color_index %= WHEEL_COLORS.len();
                    }
                }
            }
        }
        if self.active_profile >= self.profiles.len() {
            self.active_profile = 0;
        }
    }

    fn active(&self) -> &HaloProfile {
        &self.profiles[self.active_profile.min(self.profiles.len().saturating_sub(1))]
    }

    fn active_mut(&mut self) -> &mut HaloProfile {
        let idx = self.active_profile.min(self.profiles.len().saturating_sub(1));
        &mut self.profiles[idx]
    }
}

/// Target slot currently waiting for the user to click a tool or menu item in the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickTarget {
    /// Replace a root slot with the picked tool/menu item.
    Root(usize),
    /// Replace an existing sub-folder item.
    SubItem(usize, usize),
}

/// Pending pick bound to the profile index that started it so profile switches cannot overwrite another profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingPick {
    pub profile_idx: usize,
    pub target: PickTarget,
}

/// Session-only transient runtime state on [`VectorcraftApp`].
#[derive(Default)]
pub(crate) struct Runtime {
    pub open: bool,
    pub center: Pos2,
    /// Pointer position when the Halo opened, used to avoid firing a sector on a stationary edge release.
    pub open_pointer: Option<Pos2>,
    /// Active document uid when the Halo opened, used to close on document switch.
    pub open_doc_uid: Option<u64>,
    /// Folder suppressed from hover auto-open after Escape closed it until the pointer leaves its icon.
    pub escape_suppressed_folder: Option<usize>,
    pub anim: f32,
    pub anim_target: f32,
    pub conn_angle_deg: Option<f32>,
    pub hovered_slot: Option<usize>,
    pub hub_hovered: bool,
    pub gear_hovered: bool,
    pub open_folder: Option<usize>,
    pub folder_anim: f32,
    pub closing_folder: bool,
    pub hovered_sub: Option<usize>,
    pub hold_active: bool,
    pub hold_mods: craft::keymap::Mods,
    pub hold_keys: Vec<egui::Key>,
    pub hold_viewport: Option<egui::ViewportId>,
    pub settings_folder_idx: Option<usize>,
    pub settings_sel_idx: usize,
    /// Active drag-to-reorder inside the settings mini Halo: `(folder_idx, src_idx, target_idx)`.
    pub settings_drag: Option<(Option<usize>, usize, usize)>,
    pub folder_icon_picker_open: bool,
    pub pick_target: Option<PendingPick>,
}

impl Runtime {
    pub(crate) fn is_visible(&self) -> bool {
        self.open || self.anim > 0.001
    }

    fn clear_hold(&mut self) {
        self.hold_active = false;
        self.hold_mods = craft::keymap::Mods::default();
        self.hold_keys.clear();
        self.hold_viewport = None;
    }

    fn start_open(&mut self, center: Pos2, pointer: Option<Pos2>, doc_uid: Option<u64>) {
        self.open = true;
        self.center = center;
        self.open_pointer = pointer;
        self.open_doc_uid = doc_uid;
        self.escape_suppressed_folder = None;
        self.anim = 0.0;
        self.anim_target = 1.0;
        self.hovered_slot = None;
        self.hovered_sub = None;
        self.hub_hovered = false;
        self.gear_hovered = false;
        self.open_folder = None;
        self.folder_anim = 0.0;
        self.closing_folder = false;
        self.conn_angle_deg = None;
        self.clear_hold();
    }

    fn start_close(&mut self) {
        self.open = false;
        self.anim_target = 0.0;
        self.hovered_slot = None;
        self.hovered_sub = None;
        self.hub_hovered = false;
        self.gear_hovered = false;
        self.open_folder = None;
        self.folder_anim = 0.0;
        self.closing_folder = false;
        self.clear_hold();
    }

    fn start_folder_open(&mut self, idx: usize) {
        if self.open_folder == Some(idx) && !self.closing_folder {
            return;
        }
        self.open_folder = Some(idx);
        self.closing_folder = false;
        self.hovered_sub = None;
        self.folder_anim = 0.0;
    }

    fn start_folder_close(&mut self) {
        if self.open_folder.is_none() {
            return;
        }
        self.closing_folder = true;
        self.hovered_sub = None;
    }
}

/// Opens (`Some(true)`), closes (`Some(false)`), or toggles (`None`) the Shortcut Halo Settings panel.
fn set_settings_panel(app: &mut VectorcraftApp, want: Option<bool>) -> Result<Value, String> {
    match want {
        Some(true) => crate::panel_docking::reveal_panel(app, PANEL_ID).map(|_| json!({ "open": true })),
        Some(false) => app.run("window.panel.close", json!({ "panel": PANEL_ID })),
        None => app.run("window.panel", json!({ "panel": PANEL_ID, "toggle": true })),
    }
}

/// Returns whether pick mode is currently waiting for a tool or menu item click.
pub(crate) fn is_picking(app: &VectorcraftApp) -> bool {
    app.shortcut_halo.pick_target.is_some()
}

fn keymap_key_to_egui(key: craft::keymap::Key) -> Option<egui::Key> {
    let name = key.to_string();
    match name.as_str() {
        "+" => Some(egui::Key::Plus),
        "=" => Some(egui::Key::Equals),
        "-" => Some(egui::Key::Minus),
        _ => egui::Key::from_name(&name),
    }
}

fn active_shortcut_keys(app: &VectorcraftApp) -> Vec<egui::Key> {
    let Some(list) = app.shortcut_overrides.get(CMD_OPEN) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for text in list.iter().filter(|s| !s.trim().is_empty()) {
        if let Ok(trigger) = crate::shortcut_editor::parse_trigger(text)
            && let Some(chord) = trigger.chord()
            && let Some(key) = keymap_key_to_egui(chord.key)
            && seen.insert(key)
        {
            keys.push(key);
        }
    }
    keys
}

/// Records only the activation chord's modifiers and key(s) so unrelated held keys cannot trigger Flick-to-Fire.
pub(crate) fn note_key_open(app: &mut VectorcraftApp, ctx: &egui::Context, mods: craft::keymap::Mods, shortcut_chord: Option<craft::keymap::Chord>) {
    if app.shortcut_halo.open && app.ui.shortcut_halo.active().flick_to_fire {
        let current_vp = ctx.viewport_id();
        let focused_vp = ctx.input(|i| {
            if i.focused {
                egui::ViewportId::ROOT
            } else {
                i.raw.viewports.iter().find_map(|(&id, info)| (info.focused == Some(true)).then_some(id)).unwrap_or(current_vp)
            }
        });
        let bound_keys = active_shortcut_keys(app);
        app.shortcut_halo.hold_active = true;
        app.shortcut_halo.hold_mods = mods;
        app.shortcut_halo.hold_viewport = Some(focused_vp);
        app.shortcut_halo.hold_keys = match shortcut_chord.and_then(|c| keymap_key_to_egui(c.key)) {
            Some(key) => vec![key],
            None => ctx.input_for(focused_vp, |i| bound_keys.into_iter().filter(|k| i.key_down(*k)).collect()),
        };
    }
}

/// Dispatch `ui.shortcutHalo` and `ui.shortcutHalo.settings`.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    match id {
        CMD_OPEN => {
            let want = match crate::menus::opt_bool(p, "open") {
                Ok(v) => v,
                Err(err) => return Some(Err(err)),
            };
            let next = want.unwrap_or(!app.shortcut_halo.open);
            if next {
                register_profile_icons(app.ui.shortcut_halo.active());
                let pointer =
                    app.ui_ctx.as_ref().and_then(|ctx| ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()).or(i.pointer.latest_pos())));
                let doc_uid = app.session.active().map(|s| s.uid);
                let center = cursor_or_center(app);
                app.shortcut_halo.start_open(center, pointer, doc_uid);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(ctx) = app.ui_ctx.as_ref() {
                    crate::doc_windows::focus_main_window(app, ctx);
                }
            } else {
                app.shortcut_halo.start_close();
            }
            if let Some(ctx) = app.ui_ctx.as_ref() {
                ctx.request_repaint();
            }
            Some(Ok(json!({ "open": app.shortcut_halo.open })))
        }
        CMD_SETTINGS => {
            let want = match crate::menus::opt_bool(p, "open") {
                Ok(v) => v,
                Err(err) => return Some(Err(err)),
            };
            Some(set_settings_panel(app, want))
        }
        _ => None,
    }
}

/// Starts pick mode so the next tool or menu item click assigns to `target` in the active profile.
pub(crate) fn start_pick(app: &mut VectorcraftApp, target: PickTarget) {
    let profile_idx = app.ui.shortcut_halo.active_profile.min(app.ui.shortcut_halo.profiles.len().saturating_sub(1));
    let pending = PendingPick { profile_idx, target };
    app.shortcut_halo.pick_target = Some(pending);
    let where_label = pick_target_label_en(app, pending);
    app.status(i18n_fmt("Shortcut Halo: click any tool or menu item to assign to {target} (Esc to cancel)", &[("target", &where_label)]));
    if let Some(ctx) = app.ui_ctx.as_ref() {
        ctx.request_repaint();
    }
}

fn pick_target_label_en(app: &VectorcraftApp, pending: PendingPick) -> String {
    let Some(p) = app.ui.shortcut_halo.profiles.get(pending.profile_idx) else {
        return "Slot".to_owned();
    };
    match pending.target {
        PickTarget::Root(i) => format!("Slot {}", i + 1),
        PickTarget::SubItem(fi, si) => {
            let name = p.slots.get(fi).map_or("Folder", |s| s.label.as_str());
            format!("{name} › Item {}", si + 1)
        }
    }
}

fn pick_target_label(app: &VectorcraftApp, pending: PendingPick) -> String {
    let Some(p) = app.ui.shortcut_halo.profiles.get(pending.profile_idx) else {
        return tl!("Slot").to_owned();
    };
    match pending.target {
        PickTarget::Root(i) => i18n_fmt(tl!("Slot {n}"), &[("n", &(i + 1).to_string())]),
        PickTarget::SubItem(fi, si) => {
            let name = p.slots.get(fi).map_or(tl!("Folder"), |s| s.label.as_str());
            i18n_fmt(tl!("{folder} › Item {n}"), &[("folder", name), ("n", &(si + 1).to_string())])
        }
    }
}

fn command_icon_key(command: &str) -> String {
    CommandRef::parse_key(command).map_or_else(|| command.to_owned(), |c| crate::keymap::entry_key(&c))
}

fn friendly_command_label(command: &str) -> String {
    if let Some(tool) = command.strip_prefix("tool:") {
        return vectorcraft_tools::tool_info(tool).map_or_else(|| tool.to_owned(), |info| info.label.to_owned());
    }
    let entry = command_icon_key(command);
    if let Some(panel) = entry.strip_prefix("panel:") {
        return crate::state::rail_panel(panel).map_or_else(|| panel.to_owned(), |(_, label, _)| label.to_owned());
    }
    if let Some(found) = QUICK_COMMANDS.iter().find(|(id, _)| *id == command) {
        return found.1.to_owned();
    }
    let base_id = CommandRef::parse_key(command).map_or_else(|| command.to_owned(), |c| c.id);
    if let Some(spec) = vectorcraft_engine::find_command(&base_id) {
        return spec.label.trim_end_matches('…').to_owned();
    }
    if let Some(ui_cmd) = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == base_id) {
        return ui_cmd.1.trim_end_matches('…').to_owned();
    }
    base_id
}

fn fallback_slot_label(slot: &HaloSlot) -> String {
    if slot.folder.is_some() {
        "Folder".to_owned()
    } else if !slot.command.trim().is_empty() {
        friendly_command_label(&slot.command)
    } else {
        "Empty".to_owned()
    }
}

/// Returns true when a picked menu row is tied to a specific right-clicked object, artboard, or text range.
fn is_object_specific_pick(id: &str, params: &Value) -> bool {
    if id == "plugin.dialog" {
        return false;
    }
    if matches!(id, "text.editRange") || id.starts_with("intertwine.") {
        return true;
    }
    let Some(obj) = params.as_object() else {
        return false;
    };
    obj.keys()
        .any(|k| matches!(k.as_str(), "id" | "ids" | "start" | "end" | "member" | "overlap" | "indices" | "artboards" | "center" | "artboardsAt"))
}

/// Intercepts a menu click or command while in pick mode; returns `true` when consumed.
pub(crate) fn intercept_pick_command(app: &mut VectorcraftApp, id: &str, params: &Value, row_label: Option<&str>) -> bool {
    let Some(target) = app.shortcut_halo.pick_target else {
        return false;
    };
    if matches!(id, CMD_OPEN | CMD_SETTINGS) || (id == "window.panel" && params.get("panel").and_then(Value::as_str) == Some(PANEL_ID)) {
        return false;
    }
    if is_object_specific_pick(id, params) {
        app.status("Shortcut Halo: that menu item targets a specific object and cannot be saved to a slot");
        return true;
    }
    let key = if id == "tool.select"
        && let Some(tool) = params.get("tool").and_then(Value::as_str)
    {
        format!("tool:{tool}")
    } else {
        CommandRef::with_params(id, params.clone()).key()
    };
    let label = row_label
        .map(|s| s.trim().trim_end_matches('…').trim())
        .filter(|s| !s.is_empty())
        .map_or_else(|| friendly_command_label(&key), str::to_owned);
    assign_picked(app, target, &key, &label);
    true
}

/// Intercepts a toolbar tool click while in pick mode; returns `true` when consumed.
pub(crate) fn intercept_pick_tool(app: &mut VectorcraftApp, tool: &str) -> bool {
    let Some(target) = app.shortcut_halo.pick_target else {
        return false;
    };
    let key = format!("tool:{tool}");
    let label = friendly_command_label(&key);
    assign_picked(app, target, &key, &label);
    true
}

fn assign_picked(app: &mut VectorcraftApp, pending: PendingPick, command: &str, label: &str) {
    app.shortcut_halo.pick_target = None;
    let Some(p) = app.ui.shortcut_halo.profiles.get_mut(pending.profile_idx) else {
        return;
    };
    let mut assigned = false;
    match pending.target {
        PickTarget::Root(i) => {
            if let Some(slot) = p.slots.get_mut(i) {
                slot.command = command.to_owned();
                slot.label = label.to_owned();
                slot.folder = None;
                assigned = true;
            }
        }
        PickTarget::SubItem(fi, si) => {
            if let Some(item) = p.slots.get_mut(fi).and_then(|s| s.folder.as_mut()).and_then(|f| f.items.get_mut(si)) {
                item.command = command.to_owned();
                item.label = label.to_owned();
                assigned = true;
            }
        }
    }
    if assigned {
        app.ui.shortcut_halo.sanitize();
        register_profile_icons(app.ui.shortcut_halo.active());
        app.status(i18n_fmt("Shortcut Halo: assigned {label}", &[("label", label)]));
    }
    if let Some(ctx) = app.ui_ctx.as_ref() {
        ctx.request_repaint();
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Escape chain hook: cancels pick mode -> open sub-folder fan -> Halo overlay.
pub(crate) fn escape(app: &mut VectorcraftApp) -> bool {
    if app.shortcut_halo.pick_target.is_some() {
        app.shortcut_halo.pick_target = None;
        app.status("Shortcut Halo selection canceled");
        return true;
    }
    if app.shortcut_halo.open_folder.is_some() && !app.shortcut_halo.closing_folder {
        app.shortcut_halo.escape_suppressed_folder = app.shortcut_halo.open_folder;
        app.shortcut_halo.start_folder_close();
        return true;
    }
    if app.shortcut_halo.open {
        app.shortcut_halo.start_close();
        return true;
    }
    false
}

fn active_shortcut_label(app: &VectorcraftApp) -> String {
    if let Some(list) = app.shortcut_overrides.get(CMD_OPEN) {
        let joined: Vec<&str> = list.iter().map(String::as_str).filter(|s| !s.trim().is_empty()).collect();
        if !joined.is_empty() {
            return joined.join(", ");
        }
    }
    tl!("Unassigned").to_owned()
}

fn cursor_or_center(app: &VectorcraftApp) -> Pos2 {
    let Some(ctx) = app.ui_ctx.as_ref() else {
        return pos2(520.0, 360.0);
    };
    let screen = ctx.content_rect();
    let raw = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()).or(i.pointer.latest_pos())).unwrap_or_else(|| screen.center());
    let profile = app.ui.shortcut_halo.active();
    let m = profile.size.metrics();
    let max_fan = profile
        .slots
        .iter()
        .filter_map(|s| s.folder.as_ref())
        .map(|f| {
            let count = f.items.iter().filter(|it| !it.is_empty()).count();
            if count == 0 { 0.0 } else { subfolder_fan(m, count).0 }
        })
        .fold(0.0_f32, f32::max);
    let desired_pad = m.orbit + max_fan + m.node_r + 8.0;
    let pad_x = desired_pad.min(screen.width() * 0.5);
    let pad_y = desired_pad.min(screen.height() * 0.5);
    pos2(
        raw.x.clamp(screen.left() + pad_x, (screen.right() - pad_x).max(screen.left() + pad_x)),
        raw.y.clamp(screen.top() + pad_y, (screen.bottom() - pad_y).max(screen.top() + pad_y)),
    )
}

fn register_profile_icons(profile: &HaloProfile) {
    let mut ids: Vec<String> = Vec::new();
    for s in &profile.slots {
        if !s.command.is_empty() {
            ids.push(command_icon_key(&s.command));
        }
        if let Some(f) = s.folder.as_ref() {
            for item in &f.items {
                if !item.command.is_empty() {
                    ids.push(command_icon_key(&item.command));
                }
            }
        }
    }
    for (id, _) in QUICK_COMMANDS {
        ids.push((*id).to_owned());
    }
    cmd_icons::register_for(ids.iter().map(String::as_str));
}

fn resolve_icon(command: &str, tools: ToolIcons) -> Option<&'static str> {
    if command.trim().is_empty() {
        return None;
    }
    let entry = command_icon_key(command);
    cmd_items::icon(&entry, tools).or_else(|| cmd_items::icon(command, tools)).or_else(|| {
        let cmd = command.strip_prefix("tool:").map_or(command, |t| t);
        let mapped = tools.tool_icon(cmd);
        has_icon(&IconId::new(mapped)).then_some(mapped)
    })
}

fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.45_f32;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

fn ease_in_cubic(t: f32) -> f32 {
    t * t * t
}

fn angle_rad(deg: f32) -> f32 {
    (deg - 90.0).to_radians()
}

fn draw_dashed_line(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke, dash: f32, gap: f32) {
    let delta = b - a;
    let len = delta.length();
    if len < 1.0 {
        return;
    }
    let dir = delta / len;
    let stride = (dash + gap).max(1.0);
    let steps = (len / stride).ceil() as usize;
    for k in 0..steps {
        let dist = k as f32 * stride;
        let end = (dist + dash).min(len);
        painter.line_segment([a + dir * dist, a + dir * end], stroke);
    }
}

fn slot_availability(app: &VectorcraftApp, command: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Ok(());
    }
    if command.starts_with("tool:") || command.starts_with("panel:") {
        return Ok(());
    }
    let cmd_ref = CommandRef::parse_key(command).unwrap_or_else(|| CommandRef::new(command));
    if crate::menus::hidden_by_home(app, &cmd_ref.id) {
        return Err(crate::toolbar::UNDER_HOME.to_owned());
    }
    if let Some(reason) = crate::palette::refusal(app, &cmd_ref) {
        return Err(reason);
    }
    Ok(())
}

fn run_slot_command(app: &mut VectorcraftApp, command: &str, label: &str) {
    if command.trim().is_empty() {
        return;
    }
    if let Err(reason) = slot_availability(app, command) {
        app.status(i18n_fmt("Shortcut Halo ({label}): {error}", &[("label", label), ("error", &reason)]));
        return;
    }
    if let Some(tool) = command.strip_prefix("tool:") {
        app.select_tool(tool);
    } else if let Some(panel) = command.strip_prefix("panel:") {
        if let Err(err) = crate::panel_docking::reveal_panel(app, panel) {
            app.status(i18n_fmt("Shortcut Halo ({label}): {error}", &[("label", label), ("error", &err)]));
        }
    } else if let Some(cmd_ref) = CommandRef::parse_key(command) {
        // Replay menu commands through the menu dispatcher so dialog/slider commands behave like menu clicks.
        crate::menus::invoke(app, &cmd_ref.id, cmd_ref.params);
    } else {
        crate::menus::invoke(app, command, json!({}));
    }
}

/// Renders the radial Shortcut Halo overlay and the floating **Shortcut Halo Settings** panel.
pub fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if !app.shortcut_halo.is_visible() && app.shortcut_halo.pick_target.is_none() {
        return;
    }
    let ctx = ui.ctx().clone();
    let profile = app.ui.shortcut_halo.active().clone();

    // Advance open/close and sub-folder animations smoothly.
    let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
    let mut animating = false;
    if app.shortcut_halo.anim != app.shortcut_halo.anim_target {
        let speed = if app.shortcut_halo.anim_target > app.shortcut_halo.anim { 1.0 / 0.24 } else { 1.0 / 0.17 };
        if app.shortcut_halo.anim_target > app.shortcut_halo.anim {
            app.shortcut_halo.anim = (app.shortcut_halo.anim + dt * speed).min(app.shortcut_halo.anim_target);
        } else {
            app.shortcut_halo.anim = (app.shortcut_halo.anim - dt * speed).max(app.shortcut_halo.anim_target);
        }
        animating = true;
    }
    if app.shortcut_halo.open_folder.is_some() {
        let target = if app.shortcut_halo.closing_folder { 0.0 } else { 1.0 };
        if (app.shortcut_halo.folder_anim - target).abs() > 0.001 {
            let speed = if target > app.shortcut_halo.folder_anim { 1.0 / 0.22 } else { 1.0 / 0.16 };
            if target > app.shortcut_halo.folder_anim {
                app.shortcut_halo.folder_anim = (app.shortcut_halo.folder_anim + dt * speed).min(target);
            } else {
                app.shortcut_halo.folder_anim = (app.shortcut_halo.folder_anim - dt * speed).max(target);
            }
            animating = true;
        } else if app.shortcut_halo.closing_folder {
            app.shortcut_halo.open_folder = None;
            app.shortcut_halo.closing_folder = false;
            app.shortcut_halo.hovered_sub = None;
        }
    }

    // Close a tap-opened ring on focus loss, modal dialog open, active document change, or outside press.
    let focused = crate::font_library::app_focused(&ctx);
    if app.shortcut_halo.open {
        let cur_doc_uid = app.session.active().map(|s| s.uid);
        let outside_press =
            ctx.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| !point_hits_halo(&app.shortcut_halo, &profile, p)));
        if !focused || app.any_dialog_open() || cur_doc_uid != app.shortcut_halo.open_doc_uid || outside_press {
            app.shortcut_halo.start_close();
        }
    }

    // Update hover state from the live pointer before checking Flick-to-Fire so the release frame always
    // resolves the current target (including moving onto the cancel hub on release).
    if app.shortcut_halo.is_visible() {
        update_halo_hover(app, &ctx, &profile);
    }

    // Flick-to-Fire: releasing the chord that opened the Halo while any app window is focused runs the live hovered command.
    if app.shortcut_halo.open && app.shortcut_halo.hold_active && profile.flick_to_fire {
        if !focused {
            app.shortcut_halo.clear_hold();
        } else {
            let has_chord = !app.shortcut_halo.hold_keys.is_empty()
                || app.shortcut_halo.hold_mods.alt
                || app.shortcut_halo.hold_mods.ctrl
                || app.shortcut_halo.hold_mods.shift
                || app.shortcut_halo.hold_mods.cmd;
            let key_vp = app.shortcut_halo.hold_viewport.unwrap_or_else(|| ctx.viewport_id());
            let released = has_chord
                && ctx.input_for(key_vp, |i| {
                    let mod_up = (app.shortcut_halo.hold_mods.alt && !i.modifiers.alt)
                        || (app.shortcut_halo.hold_mods.ctrl && !i.modifiers.ctrl)
                        || (app.shortcut_halo.hold_mods.shift && !i.modifiers.shift)
                        || (app.shortcut_halo.hold_mods.cmd && !i.modifiers.command);
                    let key_up = app.shortcut_halo.hold_keys.iter().any(|k| !i.key_down(*k));
                    mod_up || key_up
                });
            if released {
                // Resolve directly from the live pointer against the final ring geometry so fast flicks
                // work even before the open animation finishes, while stationary releases near a window
                // edge fire nothing.
                let fired = resolve_flick_target(app, &ctx, &profile);
                app.shortcut_halo.clear_hold();
                if let Some((cmd, lbl)) = fired {
                    app.shortcut_halo.start_close();
                    run_slot_command(app, &cmd, &lbl);
                }
            }
        }
    }

    if app.shortcut_halo.is_visible() {
        let visuals = ui.visuals().clone();
        draw_halo_overlay(app, &ctx, &visuals, &profile, dt, &mut animating);
    }

    if let Some(pending) = app.shortcut_halo.pick_target {
        draw_pick_banner(app, &ctx, ui.visuals(), pending);
    }

    if animating {
        ctx.request_repaint();
    }
}

fn draw_pick_banner(app: &mut VectorcraftApp, ctx: &egui::Context, visuals: &egui::Visuals, pending: PendingPick) {
    let where_label = pick_target_label(app, pending);
    let screen = ctx.content_rect();
    let mut cancel = false;
    egui::Area::new(egui::Id::unique("shortcut_halo_pick_banner"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, vec2(0.0, (screen.top() + 14.0).max(14.0)))
        .show(ctx, |ui| {
            egui::Frame::popup(&ctx.global_style())
                .fill(visuals.panel_fill)
                .stroke(Stroke::new(1.5, WHEEL_COLORS[5]))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let msg = i18n_fmt(tl!("Pick mode: click any tool or menu item to assign to {target}"), &[("target", &where_label)]);
                        ui.label(egui::RichText::new(msg).strong());
                        if ui.small_button(tl!("Cancel (Esc)")).clicked() {
                            cancel = true;
                        }
                    });
                });
        });
    if cancel {
        app.shortcut_halo.pick_target = None;
        app.status("Shortcut Halo selection canceled");
    }
}

/// Computes `(fan_radius, spread_deg, step_deg)` so sub-folder fans scale smoothly with item count.
fn subfolder_fan(m: Metrics, count: usize) -> (f32, f32, f32) {
    if count <= 1 {
        return ((m.node_r * 2.0 + 22.0).max(m.orbit * 0.68), 0.0, 0.0);
    }
    let spread = ((count - 1) as f32 * 34.0).clamp(52.0, 170.0);
    let step = spread / (count - 1) as f32;
    let base_r = ((m.node_r * 2.0 + 20.0) + (count as f32 - 1.0) * (m.node_r * 0.42)).max(m.orbit * 0.72);
    // Guarantee comfortable spacing between adjacent sub-items at every count and Halo size.
    let min_chord = m.node_r * 2.0 + 10.0;
    let half_step_sin = (step * 0.5).to_radians().sin().max(0.15);
    let chord_r = min_chord / (2.0 * half_step_sin);
    (base_r.max(chord_r), spread, step)
}

fn pointer_moved_since_open(rt: &Runtime, p: Pos2) -> bool {
    rt.open_pointer.is_some_and(|op| p.distance(op) >= 6.0)
}

fn center_was_shifted(rt: &Runtime) -> bool {
    rt.open_pointer.is_some_and(|op| op.distance(rt.center) > 1.0)
}

fn current_highlight_idx(rt: &Runtime, profile: &HaloProfile) -> Option<usize> {
    if rt.hub_hovered || rt.gear_hovered {
        None
    } else if rt.open_folder.is_some() && !rt.closing_folder {
        rt.open_folder
    } else {
        rt.hovered_slot
    }
    .filter(|&i| profile.slots.get(i).is_some_and(|s| !s.is_empty()))
}

struct NodeGeom {
    pos: Pos2,
    radius: f32,
    opacity: f32,
    scale: f32,
    hit_rect: Rect,
}

fn root_node_geom(rt: &Runtime, center: Pos2, n: usize, i: usize, step: f32, m: Metrics, is_active: bool) -> NodeGeom {
    let opening = rt.anim_target > 0.5;
    let raw_t = rt.anim;
    let rad = angle_rad(i as f32 * step);
    let target_pos = center + vec2(rad.cos(), rad.sin()) * m.orbit;
    let delay = if opening { (i as f32 / n as f32) * 0.25 } else { ((n - 1 - i) as f32 / n as f32) * 0.16 };
    let nt = ((raw_t - delay) / (1.0 - delay).max(0.01)).clamp(0.0, 1.0);
    let (d_fac, scale, opacity) = if opening {
        let e = ease_out_back(nt);
        (e, 0.35 + 0.65 * e, (nt * 1.6).min(1.0))
    } else {
        let inv = ease_in_cubic(nt);
        (inv, 0.35 + 0.65 * inv, inv)
    };
    let pos = center.lerp(target_pos, d_fac);
    let radius = (if is_active { m.node_r + 3.0 } else { m.node_r }) * scale;
    NodeGeom { pos, radius, opacity, scale, hit_rect: Rect::from_center_size(pos, Vec2::splat(radius * 2.0)) }
}

struct FanLayout {
    center: Pos2,
    len: usize,
    start_deg: f32,
    step_deg: f32,
    radius: f32,
}

fn sub_node_geom(rt: &Runtime, fan: &FanLayout, j: usize, m: Metrics) -> NodeGeom {
    let a = angle_rad(fan.start_deg + j as f32 * fan.step_deg);
    let dir = vec2(a.cos(), a.sin());
    let delay =
        if !rt.closing_folder { (j as f32 / fan.len.max(1) as f32) * 0.25 } else { ((fan.len - 1 - j) as f32 / fan.len.max(1) as f32) * 0.18 };
    let nt = ((rt.folder_anim - delay) / (1.0 - delay).max(0.01)).clamp(0.0, 1.0);
    let (d_fac, scale, opacity) = if !rt.closing_folder {
        let e = ease_out_back(nt);
        (e, 0.35 + 0.65 * e, (nt * 1.7).min(1.0))
    } else {
        let inv = ease_in_cubic(nt);
        (inv, 0.35 + 0.65 * inv, inv)
    };
    let pos = fan.center + dir * (fan.radius * d_fac);
    let is_sub_active = !rt.hub_hovered && !rt.gear_hovered && rt.hovered_sub == Some(j);
    let radius = (if is_sub_active { m.node_r + 2.5 } else { m.node_r }) * scale;
    NodeGeom { pos, radius, opacity, scale, hit_rect: Rect::from_center_size(pos, Vec2::splat(radius * 2.0)) }
}

struct HubGeom {
    radius: f32,
    opacity: f32,
    scale: f32,
    hit_rect: Rect,
}

fn hub_geom(rt: &Runtime, center: Pos2, m: Metrics) -> HubGeom {
    let opening = rt.anim_target > 0.5;
    let raw_t = rt.anim;
    let opacity = if opening { (raw_t / 0.55).clamp(0.0, 1.0) } else { (1.0 - ((1.0 - raw_t) - 0.3).max(0.0) / 0.7).clamp(0.0, 1.0) };
    let scale = if opening { 0.45 + 0.55 * ease_out_back(opacity) } else { 0.45 + 0.55 * (1.0 - ease_in_cubic(1.0 - opacity)) };
    let radius = m.hub_r * scale * if rt.hub_hovered { 1.12 } else { 1.0 };
    HubGeom { radius, opacity, scale, hit_rect: Rect::from_center_size(center, Vec2::splat(radius * 2.0)) }
}

struct GearGeom {
    pos: Pos2,
    radius: f32,
    opacity: f32,
    hit_rect: Rect,
}

fn gear_geom(rt: &Runtime, center: Pos2, m: Metrics) -> GearGeom {
    let opening = rt.anim_target > 0.5;
    let raw_t = rt.anim;
    let gear_offset = vec2(-(m.hub_r + 7.5), -(m.hub_r + 7.5));
    let opacity = if opening { ((raw_t - 0.08) / 0.55).clamp(0.0, 1.0) } else { (1.0 - ((1.0 - raw_t) - 0.25).max(0.0) / 0.7).clamp(0.0, 1.0) };
    let pos = center + gear_offset * if opening { (opacity * 1.15).min(1.0) } else { opacity };
    let radius = 10.0 * (if opening { 0.4 + 0.6 * ease_out_back(opacity) } else { opacity }) * if rt.gear_hovered { 1.14 } else { 1.0 };
    GearGeom { pos, radius, opacity, hit_rect: Rect::from_center_size(pos, Vec2::splat(radius * 2.0 + 4.0)) }
}

fn resolve_flick_target(app: &VectorcraftApp, ctx: &egui::Context, profile: &HaloProfile) -> Option<(String, String)> {
    let p = ctx.input(|i| i.pointer.hover_pos())?;
    if !pointer_moved_since_open(&app.shortcut_halo, p) {
        return None;
    }
    let m = profile.size.metrics();
    let n = profile.visible_count().max(1);
    let step = 360.0 / n as f32;
    let center = app.shortcut_halo.center;
    let gear_pos = center + vec2(-(m.hub_r + 7.5), -(m.hub_r + 7.5));
    if p.distance(gear_pos) <= 12.0 || p.distance(center) <= m.hub_r + 4.0 {
        return None;
    }
    if let Some(fi) = app.shortcut_halo.open_folder
        && !app.shortcut_halo.closing_folder
        && let Some(folder) = profile.slots.get(fi).and_then(|s| s.folder.as_ref())
    {
        let visible: Vec<&HaloSlot> = folder.items.iter().filter(|it| !it.is_empty()).collect();
        let f_deg = fi as f32 * step;
        let f_rad = angle_rad(f_deg);
        let f_center = center + vec2(f_rad.cos(), f_rad.sin()) * m.orbit;
        let (fan_r, spread, s_step) = subfolder_fan(m, visible.len());
        let s_start = f_deg - spread * 0.5;
        for (j, item) in visible.iter().enumerate() {
            let a = angle_rad(s_start + j as f32 * s_step);
            let sc = f_center + vec2(a.cos(), a.sin()) * fan_r;
            if p.distance(sc) <= m.node_r + 3.0 {
                // Return unavailable items too so `run_slot_command` reports the refusal reason in the status bar.
                return Some((item.command.clone(), item.label.clone()));
            }
        }
        // Do not fall back to root sectors when releasing between items of an open folder.
        return None;
    }
    // When the ring center was clamped away from the cursor near a window edge, require the pointer
    // to sit directly on a visible item so a small nudge cannot fire an item on the opposite side.
    if center_was_shifted(&app.shortcut_halo) {
        for (i, slot) in profile.slots.iter().take(n).enumerate() {
            if slot.folder.is_some() || slot.is_empty() {
                continue;
            }
            let rad = angle_rad(i as f32 * step);
            let pos = center + vec2(rad.cos(), rad.sin()) * m.orbit;
            if p.distance(pos) <= m.node_r + 4.0 {
                return Some((slot.command.clone(), slot.label.clone()));
            }
        }
        return None;
    }
    let delta = p - center;
    let mut deg = delta.y.atan2(delta.x).to_degrees() + 90.0;
    if deg < 0.0 {
        deg += 360.0;
    }
    let sector = (((deg + step * 0.5) % 360.0) / step).floor() as usize % n;
    let slot = profile.slots.get(sector)?;
    if slot.folder.is_none() && !slot.is_empty() { Some((slot.command.clone(), slot.label.clone())) } else { None }
}

fn point_hits_halo(rt: &Runtime, profile: &HaloProfile, p: Pos2) -> bool {
    let m = profile.size.metrics();
    let n = profile.visible_count().max(1);
    let step = 360.0 / n as f32;
    let center = rt.center;
    if hub_geom(rt, center, m).hit_rect.contains(p) || gear_geom(rt, center, m).hit_rect.contains(p) {
        return true;
    }
    let highlight_idx = current_highlight_idx(rt, profile);
    for (i, slot) in profile.slots.iter().take(n).enumerate() {
        if slot.is_empty() {
            continue;
        }
        if root_node_geom(rt, center, n, i, step, m, highlight_idx == Some(i)).hit_rect.contains(p) {
            return true;
        }
    }
    if let Some(fi) = rt.open_folder
        && let Some(folder) = profile.slots.get(fi).and_then(|s| s.folder.as_ref())
    {
        let visible_len = folder.items.iter().filter(|it| !it.is_empty()).count();
        if visible_len > 0 {
            let f_deg = fi as f32 * step;
            let f_rad = angle_rad(f_deg);
            let f_center = center + vec2(f_rad.cos(), f_rad.sin()) * m.orbit;
            let (fan_r, spread, s_step) = subfolder_fan(m, visible_len);
            let s_start = f_deg - spread * 0.5;
            let layout = FanLayout { center: f_center, len: visible_len, start_deg: s_start, step_deg: s_step, radius: fan_r };
            for j in 0..visible_len {
                if sub_node_geom(rt, &layout, j, m).hit_rect.contains(p) {
                    return true;
                }
            }
        }
    }
    false
}

fn update_halo_hover(app: &mut VectorcraftApp, ctx: &egui::Context, profile: &HaloProfile) {
    if !app.shortcut_halo.open {
        return;
    }
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    // If the pointer was outside the window when the ring opened, capture the first position seen.
    if app.shortcut_halo.open_pointer.is_none()
        && let Some(p) = pointer
    {
        app.shortcut_halo.open_pointer = Some(p);
    }
    if app.shortcut_halo.anim < 0.85 {
        return;
    }
    let Some(p) = pointer else {
        app.shortcut_halo.hovered_slot = None;
        app.shortcut_halo.hovered_sub = None;
        app.shortcut_halo.hub_hovered = false;
        app.shortcut_halo.gear_hovered = false;
        return;
    };
    let m = profile.size.metrics();
    let n = profile.visible_count().max(1);
    let step = 360.0 / n as f32;
    let center = app.shortcut_halo.center;
    let gear_offset = vec2(-(m.hub_r + 7.5), -(m.hub_r + 7.5));
    let gear_pos = center + gear_offset;
    let gear_r = 10.0;

    let gear_hit = p.distance(gear_pos) <= gear_r + 2.0;
    let hub_hit = !gear_hit && p.distance(center) <= m.hub_r + 4.0;
    app.shortcut_halo.gear_hovered = gear_hit;
    app.shortcut_halo.hub_hovered = hub_hit;

    // Check fanned sub-items first when a sub-folder is expanded (empty items are hidden).
    let mut sub_hit = None;
    if let Some(fi) = app.shortcut_halo.open_folder
        && !app.shortcut_halo.closing_folder
        && app.shortcut_halo.folder_anim >= 0.5
        && let Some(folder) = profile.slots.get(fi).and_then(|s| s.folder.as_ref())
    {
        let f_deg = fi as f32 * step;
        let f_rad = angle_rad(f_deg);
        let f_center = center + vec2(f_rad.cos(), f_rad.sin()) * m.orbit;
        let items_len = folder.items.iter().filter(|it| !it.is_empty()).count();
        let (fan_r, spread, s_step) = subfolder_fan(m, items_len);
        let s_start = f_deg - spread * 0.5;
        if app.shortcut_halo.hovered_sub.is_some_and(|si| si >= items_len) {
            app.shortcut_halo.hovered_sub = None;
        }
        for j in 0..items_len {
            let a = angle_rad(s_start + j as f32 * s_step);
            let sc = f_center + vec2(a.cos(), a.sin()) * fan_r;
            if p.distance(sc) <= m.node_r + 3.0 {
                sub_hit = Some(j);
                break;
            }
        }
    }
    app.shortcut_halo.hovered_sub = sub_hit;

    // Check direct hover on any visible root icon node (used for auto-open & auto-close folder fan).
    let mut direct_root_hit = None;
    for (i, slot) in profile.slots.iter().take(n).enumerate() {
        if slot.is_empty() {
            continue;
        }
        let rad = angle_rad(i as f32 * step);
        let pos = center + vec2(rad.cos(), rad.sin()) * m.orbit;
        if p.distance(pos) <= m.node_r + 4.0 {
            direct_root_hit = Some(i);
            break;
        }
    }

    if let Some(sup) = app.shortcut_halo.escape_suppressed_folder
        && direct_root_hit != Some(sup)
    {
        app.shortcut_halo.escape_suppressed_folder = None;
    }

    if let Some(ri) = direct_root_hit
        && let Some(slot) = profile.slots.get(ri)
    {
        if slot.folder.is_some() {
            if app.shortcut_halo.escape_suppressed_folder != Some(ri) {
                app.shortcut_halo.start_folder_open(ri);
            }
            app.shortcut_halo.hovered_slot = Some(ri);
        } else if app.shortcut_halo.open_folder.is_some() && !app.shortcut_halo.closing_folder {
            app.shortcut_halo.start_folder_close();
            app.shortcut_halo.hovered_slot = Some(ri);
        }
    }

    if hub_hit || gear_hit {
        app.shortcut_halo.hovered_slot = None;
    } else if app.shortcut_halo.open_folder.is_some() && !app.shortcut_halo.closing_folder {
        app.shortcut_halo.hovered_slot = app.shortcut_halo.open_folder;
    } else if let Some(ri) = direct_root_hit {
        app.shortcut_halo.hovered_slot = Some(ri);
    } else if !center_was_shifted(&app.shortcut_halo) && pointer_moved_since_open(&app.shortcut_halo, p) && p.distance(center) > m.hub_r + 3.0 {
        let delta = p - center;
        let mut deg = delta.y.atan2(delta.x).to_degrees() + 90.0;
        if deg < 0.0 {
            deg += 360.0;
        }
        let sector = (((deg + step * 0.5) % 360.0) / step).floor() as usize % n;
        app.shortcut_halo.hovered_slot = if profile.slots[sector].is_empty() { None } else { Some(sector) };
    } else {
        app.shortcut_halo.hovered_slot = None;
    }
}

struct FanData {
    folder_idx: usize,
    center: Pos2,
    items: Vec<HaloSlot>,
    start_deg: f32,
    step_deg: f32,
    radius: f32,
}

struct HaloStyle {
    card_bg: Color32,
    border_col: Color32,
    fg_col: Color32,
    muted_col: Color32,
    bg_alpha: u8,
    icon_alpha: f32,
}

#[derive(Default)]
struct OverlayOutcome {
    pending_run: Option<(String, String)>,
    pending_pick: Option<PickTarget>,
    want_close: bool,
    want_open_settings: bool,
}

fn update_connector_angle(rt: &mut Runtime, highlight_idx: Option<usize>, step: f32, dt: f32, animating: &mut bool) {
    let Some(idx) = highlight_idx else {
        rt.conn_angle_deg = None;
        return;
    };
    let target_deg = idx as f32 * step;
    match rt.conn_angle_deg {
        None => rt.conn_angle_deg = Some(target_deg),
        Some(cur) => {
            let diff = ((target_deg - cur + 540.0) % 360.0) - 180.0;
            if diff.abs() < 0.3 {
                rt.conn_angle_deg = Some(target_deg);
            } else {
                let k = (1.0 - (-16.0 * dt).exp()).clamp(0.08, 0.5);
                rt.conn_angle_deg = Some((cur + diff * k + 360.0) % 360.0);
                *animating = true;
            }
        }
    }
}

fn draw_root_connector(painter: &egui::Painter, rt: &Runtime, profile: &HaloProfile, highlight_idx: Option<usize>, center: Pos2, m: Metrics) {
    let (Some(idx), Some(angle)) = (highlight_idx, rt.conn_angle_deg) else {
        return;
    };
    let slot = &profile.slots[idx];
    let rad = angle_rad(angle);
    let dir = vec2(rad.cos(), rad.sin());
    let start_r = m.hub_r + 3.0;
    let max_r = (m.orbit - m.node_r - 3.0).max(start_r);
    let opening = rt.anim_target > 0.5;
    let raw_t = rt.anim;
    let lp = if opening { ((raw_t - 0.18) / 0.82).clamp(0.0, 1.0) } else { (1.0 - raw_t / 0.5).clamp(0.0, 1.0) };
    let end_r = start_r + (max_r - start_r) * lp;
    let col = slot.color().linear_multiply(lp);
    draw_dashed_line(painter, center + dir * start_r, center + dir * end_r, Stroke::new(2.2, col), 5.0, 5.0);
}

fn draw_folder_leaders(painter: &egui::Painter, rt: &Runtime, profile: &HaloProfile, center: Pos2, m: Metrics, step: f32) -> Option<FanData> {
    let fi = rt.open_folder?;
    let folder_slot = profile.slots.get(fi)?;
    let folder = folder_slot.folder.as_ref()?;
    let visible_items: Vec<HaloSlot> = folder.items.iter().filter(|it| !it.is_empty()).cloned().collect();
    let items_len = visible_items.len();
    if items_len == 0 {
        return None;
    }
    let f_deg = fi as f32 * step;
    let f_rad = angle_rad(f_deg);
    let f_center = center + vec2(f_rad.cos(), f_rad.sin()) * m.orbit;
    let (fan_r, spread, s_step) = subfolder_fan(m, items_len);
    let s_start = f_deg - spread * 0.5;
    let f_accent = folder_slot.color();

    for (j, item) in visible_items.iter().enumerate() {
        let a = angle_rad(s_start + j as f32 * s_step);
        let dir = vec2(a.cos(), a.sin());
        let delay = if !rt.closing_folder {
            (j as f32 / items_len.max(1) as f32) * 0.25
        } else {
            ((items_len - 1 - j) as f32 / items_len.max(1) as f32) * 0.18
        };
        let nt = ((rt.folder_anim - delay) / (1.0 - delay).max(0.01)).clamp(0.0, 1.0);
        let p = if !rt.closing_folder { nt } else { 1.0 - ease_in_cubic(1.0 - nt) };
        let is_sub_hi = !rt.hub_hovered && !rt.gear_hovered && rt.hovered_sub == Some(j);
        let base_alpha = if is_sub_hi { 1.0 } else { 0.52 };
        let stroke_col = if is_sub_hi { item.color() } else { f_accent }.linear_multiply(base_alpha * (p * 1.4).min(1.0));
        let a_pt = f_center + dir * (m.node_r + 5.0);
        let b_pt = f_center + dir * (fan_r - m.node_r - 2.0).max(m.node_r + 6.0);
        draw_dashed_line(painter, a_pt, a_pt.lerp(b_pt, p), Stroke::new(if is_sub_hi { 2.2 } else { 1.5 }, stroke_col), 4.0, 4.0);
    }
    Some(FanData { folder_idx: fi, center: f_center, items: visible_items, start_deg: s_start, step_deg: s_step, radius: fan_r })
}

struct OverlayCtx<'a> {
    profile: &'a HaloProfile,
    style: &'a HaloStyle,
    tools: ToolIcons,
    center: Pos2,
    n: usize,
    step: f32,
    m: Metrics,
    highlight_idx: Option<usize>,
}

fn draw_root_nodes(app: &mut VectorcraftApp, ui: &mut egui::Ui, painter: &egui::Painter, octx: &OverlayCtx<'_>, out: &mut OverlayOutcome) {
    let raw_t = app.shortcut_halo.anim;
    let folder_active = app.shortcut_halo.open_folder.is_some() && !app.shortcut_halo.closing_folder;
    let dark_icon = Color32::from_rgb(0x26, 0x26, 0x28);
    let style = octx.style;
    for (i, slot) in octx.profile.slots.iter().take(octx.n).enumerate() {
        if slot.is_empty() {
            continue;
        }
        let is_active = octx.highlight_idx == Some(i);
        let geom = root_node_geom(&app.shortcut_halo, octx.center, octx.n, i, octx.step, octx.m, is_active);
        let is_this_open = app.shortcut_halo.open_folder == Some(i);
        let available = slot.folder.is_some() || slot_availability(app, &slot.command).is_ok();
        let dim = (if folder_active && !is_this_open { 0.52 } else { 1.0 }) * if available { 1.0 } else { 0.45 };
        let accent = slot.color();

        let fill_alpha = if is_active { style.bg_alpha.max(235) } else { style.bg_alpha };
        let fill = Color32::from_rgba_unmultiplied(255, 255, 255, (fill_alpha as f32 * geom.opacity * dim) as u8);
        let stroke = Stroke::new(if is_active { 2.5 } else { 1.6 }, accent.linear_multiply(geom.opacity * dim));
        painter.circle(geom.pos, geom.radius, fill, stroke);
        if is_active {
            painter.circle_stroke(geom.pos, geom.radius + 4.0, Stroke::new(1.0, accent.linear_multiply(0.55 * geom.opacity)));
        }

        let icon_rect = Rect::from_center_size(geom.pos, Vec2::splat(octx.m.icon_side * geom.scale));
        let icon_tint = if is_active { accent } else { dark_icon }.linear_multiply(geom.opacity * dim * style.icon_alpha);
        paint_slot_icon(ui, icon_rect, slot, octx.tools, icon_tint);

        if (octx.profile.always_show_labels || is_active) && raw_t > 0.7 {
            draw_label_pill(
                painter,
                geom.pos + vec2(0.0, geom.radius + 13.0),
                &slot.label,
                style.card_bg,
                if is_active { style.muted_col } else { style.border_col },
                style.fg_col,
                geom.opacity * dim,
            );
        }

        let resp = ui.interact(geom.hit_rect, ui.scope_id().with(("halo_slot", i)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, available, slot.label.clone()));
        if resp.has_focus() {
            painter.circle_stroke(geom.pos, geom.radius + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
        }
        if resp.clicked() {
            if slot.folder.is_some() {
                app.shortcut_halo.start_folder_open(i);
            } else if slot.is_empty() {
                out.pending_pick = Some(PickTarget::Root(i));
                out.want_close = true;
            } else {
                out.pending_run = Some((slot.command.clone(), slot.label.clone()));
                out.want_close = true;
            }
        }
    }
}

fn draw_sub_nodes(app: &VectorcraftApp, ui: &mut egui::Ui, painter: &egui::Painter, octx: &OverlayCtx<'_>, fan: FanData, out: &mut OverlayOutcome) {
    let items_len = fan.items.len();
    let dark_icon = Color32::from_rgb(0x26, 0x26, 0x28);
    let style = octx.style;
    let layout = FanLayout { center: fan.center, len: items_len, start_deg: fan.start_deg, step_deg: fan.step_deg, radius: fan.radius };
    for (j, item) in fan.items.iter().enumerate() {
        let geom = sub_node_geom(&app.shortcut_halo, &layout, j, octx.m);
        let is_sub_active = !app.shortcut_halo.hub_hovered && !app.shortcut_halo.gear_hovered && app.shortcut_halo.hovered_sub == Some(j);
        let sub_avail = slot_availability(app, &item.command).is_ok();
        let dim = if sub_avail { 1.0 } else { 0.45 };
        let accent = item.color();
        let fill_alpha = if is_sub_active { style.bg_alpha.max(235) } else { style.bg_alpha };
        let fill = Color32::from_rgba_unmultiplied(255, 255, 255, (fill_alpha as f32 * geom.opacity * dim) as u8);
        let stroke = Stroke::new(if is_sub_active { 2.4 } else { 1.6 }, accent.linear_multiply(geom.opacity * dim));
        painter.circle(geom.pos, geom.radius, fill, stroke);
        let icon_rect = Rect::from_center_size(geom.pos, Vec2::splat(octx.m.icon_side * geom.scale));
        paint_slot_icon(
            ui,
            icon_rect,
            item,
            octx.tools,
            if is_sub_active { accent } else { dark_icon }.linear_multiply(geom.opacity * dim * style.icon_alpha),
        );

        if (octx.profile.always_show_labels || is_sub_active) && app.shortcut_halo.folder_anim > 0.7 {
            draw_label_pill(
                painter,
                geom.pos + vec2(0.0, geom.radius + 12.0),
                &item.label,
                style.card_bg,
                if is_sub_active { style.muted_col } else { style.border_col },
                style.fg_col,
                geom.opacity * dim,
            );
        }

        let resp = ui.interact(geom.hit_rect, ui.scope_id().with(("halo_sub", fan.folder_idx, j)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, sub_avail, item.label.clone()));
        if resp.has_focus() {
            painter.circle_stroke(geom.pos, geom.radius + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
        }
        if resp.clicked() && !item.is_empty() {
            out.pending_run = Some((item.command.clone(), item.label.clone()));
            out.want_close = true;
        }
    }
}

fn draw_center_hub(rt: &Runtime, ui: &mut egui::Ui, painter: &egui::Painter, style: &HaloStyle, center: Pos2, m: Metrics) -> bool {
    let geom = hub_geom(rt, center, m);
    let hub_hi = rt.hub_hovered;
    let hub_fill = Color32::from_rgba_unmultiplied(255, 255, 255, (if hub_hi { 242.0 } else { style.bg_alpha.max(210) as f32 } * geom.opacity) as u8);
    let hub_stroke = Stroke::new(
        if hub_hi { 2.0 } else { 1.3 },
        if hub_hi { HUB_HOVER_COLOR } else { Color32::from_rgb(0x9a, 0x9a, 0xa0) }.linear_multiply(geom.opacity),
    );
    painter.circle(center, geom.radius, hub_fill, hub_stroke);
    let x_sz = 5.5 * geom.scale;
    let x_stroke = Stroke::new(
        if hub_hi { 2.1 } else { 1.9 },
        if hub_hi { HUB_HOVER_COLOR } else { Color32::from_rgb(0x3a, 0x3a, 0x3e) }.linear_multiply(geom.opacity),
    );
    painter.line_segment([center + vec2(-x_sz, -x_sz), center + vec2(x_sz, x_sz)], x_stroke);
    painter.line_segment([center + vec2(x_sz, -x_sz), center + vec2(-x_sz, x_sz)], x_stroke);
    let hub_resp = ui.interact(geom.hit_rect, ui.scope_id().with("halo_hub"), Sense::click());
    hub_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Close Shortcut Halo")));
    if hub_resp.has_focus() {
        painter.circle_stroke(center, geom.radius + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
    }
    hub_resp.clicked()
}

fn draw_settings_gear(rt: &Runtime, ui: &mut egui::Ui, painter: &egui::Painter, style: &HaloStyle, center: Pos2, m: Metrics) -> bool {
    let geom = gear_geom(rt, center, m);
    let g_hi = rt.gear_hovered;
    let g_fill = Color32::from_rgba_unmultiplied(255, 255, 255, (if g_hi { 245.0 } else { style.bg_alpha.max(210) as f32 } * geom.opacity) as u8);
    let g_stroke = Stroke::new(
        if g_hi { 1.6 } else { 1.2 },
        if g_hi { Color32::from_rgb(0x26, 0x26, 0x28) } else { Color32::from_rgb(0x9a, 0x9a, 0xa0) }.linear_multiply(geom.opacity),
    );
    painter.circle(geom.pos, geom.radius, g_fill, g_stroke);
    let gear_rect = Rect::from_center_size(geom.pos, Vec2::splat(13.0));
    if has_icon(&IconId::new("settings")) {
        let icon_col = if g_hi { Color32::from_rgb(0x18, 0x18, 0x1a) } else { Color32::from_rgb(0x4a, 0x4a, 0x4f) };
        Icon::new(IconSpec::svg(IconId::new("settings")).data_color(DataColor::new(icon_col))).show_at(ui, gear_rect);
    }
    let gear_resp = ui.interact(geom.hit_rect, ui.scope_id().with("halo_gear"), Sense::click());
    gear_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Shortcut Halo Settings")));
    if gear_resp.has_focus() {
        painter.circle_stroke(geom.pos, geom.radius + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
    }
    gear_resp.clicked()
}

fn draw_halo_overlay(app: &mut VectorcraftApp, ctx: &egui::Context, visuals: &egui::Visuals, profile: &HaloProfile, dt: f32, animating: &mut bool) {
    let m = profile.size.metrics();
    let n = profile.visible_count().max(1);
    let step = 360.0 / n as f32;
    let center = app.shortcut_halo.center;
    let tools = ToolIcons::of(&app.session.prefs);
    let style = HaloStyle {
        card_bg: visuals.panel_fill,
        border_col: visuals.widgets.noninteractive.bg_stroke.color,
        fg_col: visuals.text_color(),
        muted_col: visuals.weak_text_color(),
        bg_alpha: (profile.icon_opacity.clamp(45, 100) as f32 / 100.0 * 255.0).round() as u8,
        icon_alpha: profile.icon_opacity.clamp(45, 100) as f32 / 100.0,
    };

    let highlight_idx = current_highlight_idx(&app.shortcut_halo, profile);
    update_connector_angle(&mut app.shortcut_halo, highlight_idx, step, dt, animating);

    let area_extent = m.orbit + 170.0;
    let area_rect = Rect::from_center_size(center, Vec2::splat(area_extent * 2.0));
    let mut out = OverlayOutcome::default();

    egui::Area::new(egui::Id::unique("shortcut_halo_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(area_rect.min)
        .interactable(app.shortcut_halo.open)
        .show(ctx, |ui| {
            ui.set_min_size(area_rect.size());
            let painter = ui.painter().clone();
            draw_root_connector(&painter, &app.shortcut_halo, profile, highlight_idx, center, m);
            let octx = OverlayCtx { profile, style: &style, tools, center, n, step, m, highlight_idx };
            let fan_data = draw_folder_leaders(&painter, &app.shortcut_halo, profile, center, m, step);
            draw_root_nodes(app, ui, &painter, &octx, &mut out);
            if let Some(fan) = fan_data {
                draw_sub_nodes(app, ui, &painter, &octx, fan, &mut out);
            }
            if draw_center_hub(&app.shortcut_halo, ui, &painter, &style, center, m) {
                out.want_close = true;
            }
            if draw_settings_gear(&app.shortcut_halo, ui, &painter, &style, center, m) {
                out.want_open_settings = true;
            }
        });

    if out.want_open_settings {
        app.shortcut_halo.start_close();
        if let Err(err) = set_settings_panel(app, Some(true)) {
            app.status(err);
        }
    }
    if out.want_close {
        app.shortcut_halo.start_close();
    }
    if let Some(target) = out.pending_pick {
        start_pick(app, target);
    }
    if let Some((cmd, lbl)) = out.pending_run {
        run_slot_command(app, &cmd, &lbl);
    }
}

fn draw_label_pill(painter: &egui::Painter, center: Pos2, label: &str, bg: Color32, border: Color32, fg: Color32, alpha: f32) {
    let font = egui::FontId::proportional(11.5);
    let galley = painter.layout_no_wrap(label.to_owned(), font, fg.linear_multiply(alpha));
    let rect = Rect::from_center_size(center, galley.size() + vec2(12.0, 6.0));
    painter.rect(
        rect,
        9.0,
        Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), (235.0 * alpha) as u8),
        Stroke::new(1.0, border.linear_multiply(alpha)),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() * 0.5, galley, fg.linear_multiply(alpha));
}

fn paint_slot_icon(ui: &mut egui::Ui, rect: Rect, slot: &HaloSlot, tools: ToolIcons, tint: Color32) {
    if let Some(folder) = slot.folder.as_ref() {
        let icon = folder
            .icon
            .as_deref()
            .and_then(|name| FOLDER_ICON_CHOICES.iter().find_map(|(id, _)| (*id == name).then_some(*id)))
            .filter(|id| has_icon(&IconId::new(id)))
            .or_else(|| has_icon(&IconId::new("dc-folder")).then_some("dc-folder"))
            .or_else(|| has_icon(&IconId::new("folder")).then_some("folder"))
            .unwrap_or("folder-open");
        if has_icon(&IconId::new(icon)) {
            Icon::new(IconSpec::svg(IconId::new(icon)).data_color(DataColor::new(tint))).show_at(ui, rect);
            return;
        }
    }
    if let Some(icon_name) = resolve_icon(&slot.command, tools)
        && has_icon(&IconId::new(icon_name))
    {
        Icon::new(IconSpec::svg(IconId::new(icon_name)).data_color(DataColor::new(tint))).show_at(ui, rect);
        return;
    }
    let painter = ui.painter();
    let c = rect.center();
    let s = rect.width() * 0.25;
    let stroke = Stroke::new(1.6, tint);
    painter.line_segment([c + vec2(-s, 0.0), c + vec2(s, 0.0)], stroke);
    painter.line_segment([c + vec2(0.0, -s), c + vec2(0.0, s)], stroke);
}

/// Native dockable **Shortcut Halo Settings** panel body (`window.panel {panel: "shortcutHaloSettings"}`).
pub fn show_panel(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    register_profile_icons(app.ui.shortcut_halo.active());
    let tools = ToolIcons::of(&app.session.prefs);
    let mut changed = false;
    let ctx = ui.ctx().clone();

    // Push a panel-unique ID scope and own a uniquely salted ScrollArea (panel is marked `host_body` in panel_docking.rs).
    ui.push_id(PANEL_ID, |ui| {
        egui::ScrollArea::vertical().id_salt(("shortcut_halo_settings_scroll", ctx.viewport_id())).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                // 1. Profile controls at the TOP of the panel.
                let profile_lbl = ui.label(egui::RichText::new(tl!("Profile")).strong().size(11.5));
                let active_idx = app.ui.shortcut_halo.active_profile.min(app.ui.shortcut_halo.profiles.len().saturating_sub(1));
                let entries: Vec<Entry<usize>> =
                    app.ui.shortcut_halo.profiles.iter().enumerate().map(|(i, prof)| Entry::new(i, prof.name.clone())).collect();
                let _ = profile_lbl;
                ui.horizontal(|ui| {
                    let out = Select::new(tl!("Profile"), Bind::given(Mixed::Same(active_idx)), &entries).show(ui);
                    if let Some(&picked_idx) = out.events.committed()
                        && picked_idx != active_idx
                    {
                        app.ui.shortcut_halo.active_profile = picked_idx;
                        app.shortcut_halo.settings_folder_idx = None;
                        app.shortcut_halo.settings_sel_idx = 0;
                        app.shortcut_halo.open_folder = None;
                        app.shortcut_halo.pick_target = None;
                        changed = true;
                    }
                    if ui.small_button(tl!("+ New")).clicked() && app.ui.shortcut_halo.profiles.len() < MAX_PROFILES {
                        let n = app.ui.shortcut_halo.profiles.len() + 1;
                        let mut created = HaloProfile::default_vector_craft();
                        created.name = i18n_fmt(tl!("Halo Profile {n}"), &[("n", &n.to_string())]);
                        app.ui.shortcut_halo.profiles.push(created);
                        app.ui.shortcut_halo.active_profile = app.ui.shortcut_halo.profiles.len() - 1;
                        app.shortcut_halo.settings_folder_idx = None;
                        app.shortcut_halo.settings_sel_idx = 0;
                        app.shortcut_halo.open_folder = None;
                        app.shortcut_halo.pick_target = None;
                        changed = true;
                    }
                    if ui.small_button(tl!("Reset")).clicked() {
                        let name = app.ui.shortcut_halo.active().name.clone();
                        let mut reset = HaloProfile::default_vector_craft();
                        reset.name = name;
                        *app.ui.shortcut_halo.active_mut() = reset;
                        app.shortcut_halo.settings_folder_idx = None;
                        app.shortcut_halo.settings_sel_idx = 0;
                        app.shortcut_halo.open_folder = None;
                        app.shortcut_halo.pick_target = None;
                        changed = true;
                    }
                });
                Divider::horizontal().show(ui);

                // 2. Centered interactive mini Halo preview & slot/folder editor (no background fill).
                draw_mini_halo_editor(app, ui, tools, &mut changed);
                Divider::horizontal().show(ui);

                // 3. Behavior checkboxes (section header removed per UX feedback).
                let p = app.ui.shortcut_halo.active_mut();
                changed |= ui.checkbox(&mut p.flick_to_fire, tl!("Flick-to-Fire on release")).changed();
                changed |= ui.checkbox(&mut p.always_show_labels, tl!("Always show labels")).changed();
                Divider::horizontal().show(ui);

                // 4. Shortcut, size, icon count, and opacity controls (label before slider; section header removed).
                let shortcut_label = active_shortcut_label(app);
                ui.horizontal(|ui| {
                    ui.label(tl!("Shortcut:"));
                    ui.label(egui::RichText::new(shortcut_label).monospace());
                    if ui.small_button(tl!("Customize…")).clicked() {
                        let _ = app.run("edit.keyboardShortcuts", json!({}));
                    }
                });
                let p = app.ui.shortcut_halo.active_mut();
                ui.horizontal_wrapped(|ui| {
                    ui.label(tl!("Halo Size:"));
                    for sz in [HaloSize::Micro, HaloSize::Compact, HaloSize::Standard, HaloSize::Large] {
                        if ui.selectable_label(p.size == sz, tl!(sz.label())).clicked() {
                            p.size = sz;
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("Root Icons:"));
                    let cur = p.visible_count();
                    for count in [6_usize, 8, 12] {
                        if ui.selectable_label(cur == count, count.to_string()).clicked() {
                            p.set_slot_count(count);
                            app.shortcut_halo.settings_folder_idx = None;
                            app.shortcut_halo.open_folder = None;
                            app.shortcut_halo.pick_target = None;
                            changed = true;
                        }
                    }
                });
                let mut opacity = p.icon_opacity as u32;
                ui.horizontal(|ui| {
                    let opacity_lbl = ui.label(tl!("Icon Opacity:"));
                    let slider_resp = ui.add(egui::Slider::new(&mut opacity, 45..=100).show_value(false)).labelled_by(opacity_lbl.id);
                    ui.ctx().accesskit_node_builder(slider_resp.id, |node| {
                        node.set_label(tl!("Icon Opacity"));
                        node.set_numeric_value(opacity as f64);
                    });
                    if slider_resp.changed() {
                        p.icon_opacity = opacity as u8;
                        changed = true;
                    }
                    ui.label(format!("{opacity}%"));
                });
            });
        });
    });

    if changed {
        app.ui.shortcut_halo.sanitize();
        ctx.request_repaint();
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

fn reorder_halo_slot(app: &mut VectorcraftApp, folder_idx: Option<usize>, src: usize, target: usize) -> Option<Vec<HaloSlot>> {
    if src == target {
        return None;
    }
    match folder_idx {
        Some(fi) => {
            let f = app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut())?;
            if src >= f.items.len() || target >= f.items.len() {
                return None;
            }
            let moved = f.items.remove(src);
            f.items.insert(target, moved);
            let updated = f.items.clone();
            app.shortcut_halo.hovered_sub = None;
            app.shortcut_halo.pick_target = None;
            Some(updated)
        }
        None => {
            let p_mut = app.ui.shortcut_halo.active_mut();
            let vis = p_mut.visible_count();
            if src >= vis || target >= vis {
                return None;
            }
            let moved = p_mut.slots.remove(src);
            p_mut.slots.insert(target, moved);
            let updated = p_mut.slots.iter().take(vis).cloned().collect();
            if let Some(of) = app.shortcut_halo.open_folder {
                app.shortcut_halo.open_folder = Some(if of == src {
                    target
                } else if src < target && of > src && of <= target {
                    of - 1
                } else if target < src && of >= target && of < src {
                    of + 1
                } else {
                    of
                });
            }
            app.shortcut_halo.hovered_sub = None;
            app.shortcut_halo.conn_angle_deg = None;
            app.shortcut_halo.pick_target = None;
            Some(updated)
        }
    }
}

fn draw_empty_folder_editor(app: &mut VectorcraftApp, ui: &mut egui::Ui, profile: &HaloProfile, fi: usize, changed: &mut bool) {
    ui.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new(i18n_fmt(tl!("{profile} › {folder} (0)"), &[("profile", &profile.name), ("folder", &profile.slots[fi].label)]))
                .weak(),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.small_button(tl!("← Root")).clicked() {
                app.shortcut_halo.settings_sel_idx = fi;
                app.shortcut_halo.settings_folder_idx = None;
                app.shortcut_halo.settings_drag = None;
            }
            if ui.small_button(tl!("+ Add")).clicked() {
                let new_idx = app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut()).map(|f| {
                    f.items.push(HaloSlot::empty(0));
                    f.items.len() - 1
                });
                if let Some(ni) = new_idx {
                    app.shortcut_halo.settings_sel_idx = ni;
                    app.shortcut_halo.settings_drag = None;
                    app.shortcut_halo.hovered_sub = None;
                    *changed = true;
                    start_pick(app, PickTarget::SubItem(fi, ni));
                }
            }
        });
    });
}

struct MiniHaloDragCtx {
    folder_idx: Option<usize>,
    center: Pos2,
    hub_r: f32,
    n: usize,
    pointer_pos: Option<Pos2>,
}

fn update_mini_halo_drag(
    app: &mut VectorcraftApp,
    dctx: &MiniHaloDragCtx,
    items: &mut Vec<HaloSlot>,
    changed: &mut bool,
) -> Option<(Option<usize>, usize, usize)> {
    if app.shortcut_halo.settings_drag.is_some_and(|(df, s, _)| df != dctx.folder_idx || s >= dctx.n) {
        app.shortcut_halo.settings_drag = None;
    }
    let (df, src, _) = app.shortcut_halo.settings_drag?;
    let mut target = src;
    if let Some(p) = dctx.pointer_pos {
        let delta = p - dctx.center;
        if delta.length() > dctx.hub_r + 2.0 {
            let mut deg = delta.y.atan2(delta.x).to_degrees() + 90.0;
            if deg < 0.0 {
                deg += 360.0;
            }
            let step_deg = 360.0 / dctx.n as f32;
            target = (((deg + step_deg * 0.5) % 360.0) / step_deg).floor() as usize % dctx.n;
        }
    }
    let active_drag = if let Some(updated) = reorder_halo_slot(app, dctx.folder_idx, src, target) {
        *items = updated;
        app.shortcut_halo.settings_sel_idx = target;
        *changed = true;
        Some((df, target, target))
    } else {
        Some((df, src, src))
    };
    app.shortcut_halo.settings_drag = active_drag;
    active_drag
}

struct MiniHaloNodeCtx {
    center: Pos2,
    orbit: f32,
    node_r: f32,
    step: f32,
    n: usize,
    sel_idx: usize,
    folder_idx: Option<usize>,
    active_drag: Option<(Option<usize>, usize, usize)>,
}

fn draw_mini_halo_nodes(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    visuals: &egui::Visuals,
    tools: ToolIcons,
    items: &[HaloSlot],
    mctx: &MiniHaloNodeCtx,
) -> (Option<PickTarget>, Option<usize>, bool) {
    let mut auto_pick = None;
    let mut drag_started_i = None;
    let mut any_drag_stopped = false;
    let icon_side = if mctx.n >= 10 { 15.0 } else { 18.0 };
    for (i, slot) in items.iter().enumerate() {
        let a = i as f32 * mctx.step - std::f32::consts::FRAC_PI_2;
        let pos = mctx.center + vec2(a.cos(), a.sin()) * mctx.orbit;
        let is_drag_src = mctx.active_drag.is_some_and(|(_, src, _)| src == i);
        let is_sel = i == mctx.sel_idx && mctx.active_drag.is_none();
        let r = if is_sel { mctx.node_r + 2.0 } else { mctx.node_r };
        let accent = slot.color();

        if is_drag_src {
            painter.circle(
                pos,
                mctx.node_r,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 20),
                Stroke::new(1.5, accent.linear_multiply(0.75)),
            );
            paint_slot_icon(ui, Rect::from_center_size(pos, Vec2::splat(icon_side)), slot, tools, accent.linear_multiply(0.32));
        } else {
            let fill = if is_sel { Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 42) } else { visuals.panel_fill };
            let stroke = Stroke::new(if is_sel { 2.0 } else { 1.2 }, if is_sel { accent } else { visuals.widgets.noninteractive.bg_stroke.color });
            painter.circle(pos, r, fill, stroke);
            paint_slot_icon(ui, Rect::from_center_size(pos, Vec2::splat(icon_side)), slot, tools, if is_sel { accent } else { visuals.text_color() });
            if let Some(f) = slot.folder.as_ref() {
                let bpos = pos + vec2(r * 0.72, -r * 0.72);
                painter.circle(bpos, 7.0, accent, Stroke::new(1.2, visuals.panel_fill));
                painter.text(bpos, egui::Align2::CENTER_CENTER, f.items.len().to_string(), egui::FontId::proportional(9.5), Color32::WHITE);
            }
        }

        let resp = ui.interact(
            Rect::from_center_size(pos, Vec2::splat(r * 2.0)),
            ui.scope_id().with(("sp_mini", i, mctx.folder_idx)),
            Sense::click_and_drag(),
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, slot.label.clone()));
        if resp.has_focus() {
            painter.circle_stroke(pos, r + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
        }
        if resp.hovered() && mctx.active_drag.is_none() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.drag_started() {
            drag_started_i = Some(i);
        }
        if resp.drag_stopped() {
            any_drag_stopped = true;
        }
        if resp.double_clicked() && mctx.active_drag.is_none() {
            if slot.folder.is_some() && mctx.folder_idx.is_none() {
                app.shortcut_halo.settings_folder_idx = Some(i);
                app.shortcut_halo.settings_sel_idx = 0;
                app.shortcut_halo.settings_drag = None;
            } else if slot.folder.is_none() {
                app.shortcut_halo.settings_sel_idx = i;
                auto_pick = Some(match mctx.folder_idx {
                    Some(fi) => PickTarget::SubItem(fi, i),
                    None => PickTarget::Root(i),
                });
            }
        } else if resp.clicked() && mctx.active_drag.is_none() {
            app.shortcut_halo.settings_sel_idx = i;
            if slot.is_empty() {
                auto_pick = Some(match mctx.folder_idx {
                    Some(fi) => PickTarget::SubItem(fi, i),
                    None => PickTarget::Root(i),
                });
            }
        }
    }
    (auto_pick, drag_started_i, any_drag_stopped)
}

fn draw_mini_halo_hub(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    visuals: &egui::Visuals,
    c: Pos2,
    hub_r: f32,
    folder_idx: Option<usize>,
) {
    painter.circle(c, hub_r, visuals.panel_fill, Stroke::new(1.2, visuals.widgets.noninteractive.bg_stroke.color));
    let txt = if folder_idx.is_some() { "←" } else { "×" };
    painter.text(c, egui::Align2::CENTER_CENTER, txt, egui::FontId::proportional(13.0), visuals.weak_text_color());
    let hub_resp = ui.interact(Rect::from_center_size(c, Vec2::splat(hub_r * 2.0)), ui.scope_id().with("sp_mini_hub"), Sense::click());
    hub_resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            if folder_idx.is_some() { tl!("Back to root") } else { tl!("Close Shortcut Halo Settings") },
        )
    });
    if hub_resp.has_focus() {
        painter.circle_stroke(c, hub_r + 3.0, Stroke::new(2.0, WHEEL_COLORS[5]));
    }
    if hub_resp.clicked() {
        if let Some(fi) = folder_idx {
            app.shortcut_halo.settings_sel_idx = fi;
            app.shortcut_halo.settings_folder_idx = None;
            app.shortcut_halo.settings_drag = None;
        } else {
            let _ = app.run("window.panel.close", json!({ "panel": PANEL_ID }));
        }
    }
}

fn draw_mini_halo_dragged_node(ui: &mut egui::Ui, visuals: &egui::Visuals, tools: ToolIcons, drag_slot: &HaloSlot, p: Pos2, node_r: f32, n: usize) {
    let painter = ui.painter().clone();
    let accent = drag_slot.color();
    let r = node_r + 3.0;
    painter.circle(
        p,
        r,
        Color32::from_rgba_unmultiplied(visuals.panel_fill.r(), visuals.panel_fill.g(), visuals.panel_fill.b(), 235),
        Stroke::new(2.2, accent),
    );
    paint_slot_icon(ui, Rect::from_center_size(p, Vec2::splat(if n >= 10 { 16.0 } else { 19.0 })), drag_slot, tools, accent);
    if let Some(f) = drag_slot.folder.as_ref() {
        let bpos = p + vec2(r * 0.72, -r * 0.72);
        painter.circle(bpos, 7.0, accent, Stroke::new(1.2, visuals.panel_fill));
        painter.text(bpos, egui::Align2::CENTER_CENTER, f.items.len().to_string(), egui::FontId::proportional(9.5), Color32::WHITE);
    }
}

fn draw_mini_halo_buttons(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    folder_idx: Option<usize>,
    sel_idx: usize,
    sel_slot: &HaloSlot,
    n: usize,
    changed: &mut bool,
) -> bool {
    let mut slot_replaced = false;
    ui.add_space(2.0);
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            let row_w = if folder_idx.is_some() { 182.0 } else { 122.0 };
            let gap = ((ui.available_width() - row_w) * 0.5).max(0.0);
            ui.add_space(gap);
            if let Some(fi) = folder_idx {
                if ui.small_button(tl!("← Root")).clicked() {
                    app.shortcut_halo.settings_sel_idx = fi;
                    app.shortcut_halo.settings_folder_idx = None;
                    app.shortcut_halo.settings_drag = None;
                }
                if ui.add_enabled(n < MAX_FOLDER_ITEMS, egui::Button::new(tl!("+ Add")).small()).clicked() {
                    let new_idx = app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut()).and_then(|f| {
                        if f.items.len() < MAX_FOLDER_ITEMS {
                            let color = f.items.len() % WHEEL_COLORS.len();
                            f.items.push(HaloSlot::empty(color));
                            Some(f.items.len() - 1)
                        } else {
                            None
                        }
                    });
                    if let Some(ni) = new_idx {
                        app.shortcut_halo.settings_sel_idx = ni;
                        app.shortcut_halo.settings_drag = None;
                        app.shortcut_halo.hovered_sub = None;
                        *changed = true;
                        start_pick(app, PickTarget::SubItem(fi, ni));
                    }
                }
                if ui.add_enabled(n > 1, egui::Button::new(tl!("Remove")).small()).clicked()
                    && let Some(f) = app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut())
                {
                    f.items.remove(sel_idx);
                    if app.shortcut_halo.settings_sel_idx >= f.items.len() {
                        app.shortcut_halo.settings_sel_idx = 0;
                    }
                    app.shortcut_halo.hovered_sub = None;
                    app.shortcut_halo.conn_angle_deg = None;
                    app.shortcut_halo.pick_target = None;
                    slot_replaced = true;
                    *changed = true;
                }
            } else {
                let btn_label = if let Some(f) = sel_slot.folder.as_ref() {
                    i18n_fmt(tl!("Open ({n})"), &[("n", &f.items.len().to_string())])
                } else {
                    tl!("+ Folder").to_owned()
                };
                if ui.small_button(btn_label).clicked() {
                    let s = &mut app.ui.shortcut_halo.active_mut().slots[sel_idx];
                    if s.folder.is_none() {
                        let name = if s.label == "Empty" { tl!("Folder").to_owned() } else { s.label.clone() };
                        *s = HaloSlot::folder(
                            &name,
                            s.color_index,
                            vec![
                                HaloSlot::action("object.group", "Group", 5),
                                HaloSlot::action("object.align {\"horizontal\":\"center\"}", "Align C", 2),
                                HaloSlot::action("edit.undo", "Undo", 0),
                            ],
                        );
                        *changed = true;
                    }
                    app.shortcut_halo.settings_folder_idx = Some(sel_idx);
                    app.shortcut_halo.settings_sel_idx = 0;
                    app.shortcut_halo.settings_drag = None;
                    app.shortcut_halo.pick_target = None;
                    slot_replaced = true;
                }
                if ui.small_button(tl!("Clear")).clicked() {
                    let s = &mut app.ui.shortcut_halo.active_mut().slots[sel_idx];
                    *s = HaloSlot::empty(s.color_index);
                    app.shortcut_halo.pick_target = None;
                    slot_replaced = true;
                    *changed = true;
                }
            }
        });
    });
    ui.add_space(4.0);
    slot_replaced
}

fn draw_mini_halo_move_buttons(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    folder_idx: Option<usize>,
    sel_idx: usize,
    n: usize,
    changed: &mut bool,
) -> bool {
    if n <= 1 {
        return false;
    }
    let mut moved = false;
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            let row_w = 154.0;
            let gap = ((ui.available_width() - row_w) * 0.5).max(0.0);
            ui.add_space(gap);
            if ui.small_button(tl!("Move Left")).clicked() {
                let target = (sel_idx + n - 1) % n;
                if reorder_halo_slot(app, folder_idx, sel_idx, target).is_some() {
                    app.shortcut_halo.settings_sel_idx = target;
                    *changed = true;
                    moved = true;
                }
            }
            if ui.small_button(tl!("Move Right")).clicked() {
                let target = (sel_idx + 1) % n;
                if reorder_halo_slot(app, folder_idx, sel_idx, target).is_some() {
                    app.shortcut_halo.settings_sel_idx = target;
                    *changed = true;
                    moved = true;
                }
            }
        });
    });
    ui.add_space(2.0);
    moved
}

fn draw_mini_halo_label_field(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    folder_idx: Option<usize>,
    sel_idx: usize,
    sel_slot: &HaloSlot,
    slot_replaced: bool,
    changed: &mut bool,
) {
    let editing_folder_root = folder_idx.is_none() && sel_slot.folder.is_some();
    let mut label_buf = sel_slot.label.clone();
    let field_label = if editing_folder_root { tl!("Folder Name") } else { tl!("Label") };
    ui.horizontal(|ui| {
        let lbl_resp = ui.label(if editing_folder_root { tl!("Folder Name:") } else { tl!("Label:") });
        let edit_resp = ui.add(egui::TextEdit::singleline(&mut label_buf).desired_width(180.0)).labelled_by(lbl_resp.id);
        ui.ctx().accesskit_node_builder(edit_resp.id, |node| {
            node.set_label(field_label);
            node.set_value(label_buf.clone());
        });
        if edit_resp.changed() {
            match folder_idx {
                Some(fi) => {
                    if let Some(it) =
                        app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut()).and_then(|f| f.items.get_mut(sel_idx))
                    {
                        it.label = label_buf.clone();
                        *changed = true;
                    }
                }
                None => {
                    let s = &mut app.ui.shortcut_halo.active_mut().slots[sel_idx];
                    s.label = label_buf.clone();
                    if let Some(f) = s.folder.as_mut() {
                        f.name = label_buf.clone();
                    }
                    *changed = true;
                }
            }
        }
        if edit_resp.lost_focus() && !slot_replaced {
            let trimmed = label_buf.trim().to_owned();
            let final_label = if trimmed.is_empty() { fallback_slot_label(sel_slot) } else { trimmed };
            match folder_idx {
                Some(fi) => {
                    if let Some(it) =
                        app.ui.shortcut_halo.active_mut().slots.get_mut(fi).and_then(|s| s.folder.as_mut()).and_then(|f| f.items.get_mut(sel_idx))
                        && it.label != final_label
                    {
                        it.label = final_label;
                        *changed = true;
                    }
                }
                None => {
                    let s = &mut app.ui.shortcut_halo.active_mut().slots[sel_idx];
                    if s.label != final_label {
                        s.label = final_label.clone();
                        if let Some(f) = s.folder.as_mut() {
                            f.name = final_label;
                        }
                        *changed = true;
                    }
                }
            }
        }
    });
}

fn draw_folder_controls(app: &mut VectorcraftApp, ui: &mut egui::Ui, sel_idx: usize, sel_slot: &HaloSlot, changed: &mut bool) {
    let cur_icon = sel_slot.folder.as_ref().and_then(|f| f.icon.as_deref()).unwrap_or("dc-folder").to_owned();
    ui.horizontal_wrapped(|ui| {
        let picker_open = app.shortcut_halo.folder_icon_picker_open;
        let btn_accent = WHEEL_COLORS[5];
        let change_btn = egui::Button::new(egui::RichText::new(tl!("Change Icon")).strong().color(Color32::WHITE))
            .fill(btn_accent)
            .stroke(Stroke::new(1.5, btn_accent));
        if ui.add(change_btn).clicked() {
            app.shortcut_halo.folder_icon_picker_open = !picker_open;
        }
        if ui.small_button(tl!("Open Sub-Halo")).clicked() {
            app.shortcut_halo.settings_folder_idx = Some(sel_idx);
            app.shortcut_halo.settings_sel_idx = 0;
            app.shortcut_halo.settings_drag = None;
            app.shortcut_halo.folder_icon_picker_open = false;
        }
        if ui.small_button(tl!("Delete Sub-Folder")).clicked() {
            let s = &mut app.ui.shortcut_halo.active_mut().slots[sel_idx];
            *s = HaloSlot::empty(s.color_index);
            if app.shortcut_halo.open_folder == Some(sel_idx) {
                app.shortcut_halo.open_folder = None;
            }
            app.shortcut_halo.folder_icon_picker_open = false;
            app.shortcut_halo.pick_target = None;
            *changed = true;
        }
    });
    if !app.shortcut_halo.folder_icon_picker_open {
        return;
    }
    draw_folder_icon_picker(app, ui, sel_idx, sel_slot.color(), &cur_icon, changed);
}

fn draw_folder_icon_picker(app: &mut VectorcraftApp, ui: &mut egui::Ui, sel_idx: usize, accent: Color32, cur_icon: &str, changed: &mut bool) {
    ui.add_space(4.0);
    let mut chosen_icon: Option<&'static str> = None;
    let dark_icon = Color32::from_rgb(0x26, 0x26, 0x28);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for (icon_id, label) in FOLDER_ICON_CHOICES {
            let is_cur = cur_icon == icon_id;
            let (tile_rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, is_cur, tl!(label)));
            if resp.has_focus() {
                ui.painter().rect_stroke(tile_rect.expand(1.5), 6.0, Stroke::new(2.0, WHEEL_COLORS[5]), egui::StrokeKind::Outside);
            }
            let fill = if is_cur {
                Color32::from_rgb(0xf4, 0xfa, 0xfd)
            } else if resp.hovered() {
                Color32::from_rgb(0xec, 0xef, 0xf4)
            } else {
                Color32::WHITE
            };
            let stroke = Stroke::new(
                if is_cur {
                    2.0
                } else if resp.hovered() {
                    1.4
                } else {
                    0.9
                },
                if is_cur {
                    accent
                } else if resp.hovered() {
                    accent.linear_multiply(0.85)
                } else {
                    Color32::from_rgb(0xc8, 0xcb, 0xd0)
                },
            );
            ui.painter().rect(tile_rect, 5.0, fill, stroke, egui::StrokeKind::Inside);
            if has_icon(&IconId::new(icon_id)) {
                let tint = if is_cur { accent } else { dark_icon };
                Icon::new(IconSpec::svg(IconId::new(icon_id)).data_color(DataColor::new(tint))).show_at(ui, tile_rect.shrink(4.0));
            }
            if resp.on_hover_text(tl!(label)).clicked() {
                chosen_icon = Some(icon_id);
            }
        }
    });
    if let Some(icon_id) = chosen_icon
        && let Some(f) = app.ui.shortcut_halo.active_mut().slots[sel_idx].folder.as_mut()
    {
        f.icon = Some(icon_id.to_owned());
        app.shortcut_halo.folder_icon_picker_open = false;
        *changed = true;
    }
}

fn draw_slot_pick_button(app: &mut VectorcraftApp, ui: &mut egui::Ui, folder_idx: Option<usize>, sel_idx: usize, sel_slot: &HaloSlot) {
    app.shortcut_halo.folder_icon_picker_open = false;
    let target = match folder_idx {
        Some(fi) => PickTarget::SubItem(fi, sel_idx),
        None => PickTarget::Root(sel_idx),
    };
    let active_profile = app.ui.shortcut_halo.active_profile.min(app.ui.shortcut_halo.profiles.len().saturating_sub(1));
    let picking_this = app.shortcut_halo.pick_target == Some(PendingPick { profile_idx: active_profile, target });
    let highlight = sel_slot.is_empty() || picking_this;
    let btn_text = if picking_this { tl!("Click any tool or menu item… (Esc)") } else { tl!("Select a tool or menu item") };
    let btn = if highlight {
        let accent = WHEEL_COLORS[5];
        egui::Button::new(egui::RichText::new(btn_text).strong().color(Color32::WHITE)).fill(accent).stroke(Stroke::new(1.5, accent))
    } else {
        egui::Button::new(btn_text)
    };
    if ui.add(btn).clicked() {
        if picking_this {
            app.shortcut_halo.pick_target = None;
        } else {
            start_pick(app, target);
        }
    }
}

fn draw_mini_halo_editor(app: &mut VectorcraftApp, ui: &mut egui::Ui, tools: ToolIcons, changed: &mut bool) {
    let profile = app.ui.shortcut_halo.active().clone();
    let folder_idx = app.shortcut_halo.settings_folder_idx.filter(|&i| profile.slots.get(i).is_some_and(|s| s.folder.is_some()));
    app.shortcut_halo.settings_folder_idx = folder_idx;

    let mut items: Vec<HaloSlot> = match folder_idx {
        Some(fi) => profile.slots[fi].folder.as_ref().map_or_else(Vec::new, |f| f.items.clone()),
        None => profile.slots.iter().take(profile.visible_count()).cloned().collect(),
    };
    let n = items.len();
    if n == 0 {
        if let Some(fi) = folder_idx {
            draw_empty_folder_editor(app, ui, &profile, fi, changed);
        }
        return;
    }
    if app.shortcut_halo.settings_sel_idx >= n {
        app.shortcut_halo.settings_sel_idx = 0;
    }

    let avail_w = ui.available_width().max(214.0);
    let (rect, _) = ui.allocate_exact_size(vec2(avail_w, 206.0), Sense::hover());
    let visuals = ui.visuals().clone();
    let painter = ui.painter().clone();
    let c = rect.center();
    let orbit = 74.0;
    let node_r = if n >= 10 { 16.0 } else { 19.0 };
    let hub_r = 12.0;
    let step = TAU / n as f32;

    let pointer_pos = ui.ctx().input(|inp| inp.pointer.interact_pos().or(inp.pointer.hover_pos()));
    let dctx = MiniHaloDragCtx { folder_idx, center: c, hub_r, n, pointer_pos };
    let mut active_drag = update_mini_halo_drag(app, &dctx, &mut items, changed);

    let sel_idx = app.shortcut_halo.settings_sel_idx.min(n - 1);
    let sel_slot = items[sel_idx].clone();

    let conn_idx = active_drag.map_or(sel_idx, |(_, src, _)| src);
    let sel_a = conn_idx as f32 * step - std::f32::consts::FRAC_PI_2;
    let sel_dir = vec2(sel_a.cos(), sel_a.sin());
    draw_dashed_line(
        &painter,
        c + sel_dir * (hub_r + 2.0),
        c + sel_dir * (orbit - node_r - 2.0),
        Stroke::new(2.0, items[conn_idx].color()),
        4.0,
        4.0,
    );

    let mctx = MiniHaloNodeCtx { center: c, orbit, node_r, step, n, sel_idx, folder_idx, active_drag };
    let (auto_pick, drag_started_i, any_drag_stopped) = draw_mini_halo_nodes(app, ui, &painter, &visuals, tools, &items, &mctx);
    if let Some(i) = drag_started_i {
        app.shortcut_halo.settings_drag = Some((folder_idx, i, i));
        app.shortcut_halo.settings_sel_idx = i;
        active_drag = Some((folder_idx, i, i));
    }

    draw_mini_halo_hub(app, ui, &painter, &visuals, c, hub_r, folder_idx);

    let crumb = match folder_idx {
        Some(fi) => {
            i18n_fmt(tl!("{profile} › {folder} ({n})"), &[("profile", &profile.name), ("folder", &profile.slots[fi].label), ("n", &n.to_string())])
        }
        None => i18n_fmt(tl!("Slot {n}"), &[("n", &(sel_idx + 1).to_string())]),
    };
    painter.text(
        pos2(rect.left() + 8.0, rect.bottom() - 8.0),
        egui::Align2::LEFT_BOTTOM,
        crumb,
        egui::FontId::proportional(11.5),
        visuals.weak_text_color(),
    );

    if let Some((_, src, _)) = active_drag {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        ui.ctx().request_repaint();
        if let (Some(drag_slot), Some(p)) = (items.get(src), pointer_pos) {
            draw_mini_halo_dragged_node(ui, &visuals, tools, drag_slot, p, node_r, n);
        }
    }

    let pointer_released = ui.ctx().input(|inp| inp.pointer.any_released() || !inp.pointer.any_down());
    if app.shortcut_halo.settings_drag.is_some_and(|(df, _, _)| df == folder_idx) && (any_drag_stopped || pointer_released) {
        app.shortcut_halo.settings_drag = None;
    }
    if let Some(target) = auto_pick {
        start_pick(app, target);
    }

    let slot_replaced = draw_mini_halo_buttons(app, ui, folder_idx, sel_idx, &sel_slot, n, changed);
    let moved = draw_mini_halo_move_buttons(app, ui, folder_idx, sel_idx, n, changed);
    let editing_folder_root = folder_idx.is_none() && sel_slot.folder.is_some();
    draw_mini_halo_label_field(app, ui, folder_idx, sel_idx, &sel_slot, slot_replaced || moved, changed);

    if editing_folder_root {
        draw_folder_controls(app, ui, sel_idx, &sel_slot, changed);
    } else {
        draw_slot_pick_button(app, ui, folder_idx, sel_idx, &sel_slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_modify_folder_with_five_items() {
        let cfg = ShortcutHaloConfig::default();
        assert_eq!(cfg.profiles.len(), 1);
        let p = cfg.active();
        assert_eq!(p.slots.len(), 8);
        assert!(p.flick_to_fire);
        assert!(!p.always_show_labels);
        let modify = p.slots.iter().find_map(|s| s.folder.as_ref()).expect("Modify sub-folder");
        assert_eq!(modify.name, "Modify");
        assert_eq!(modify.items.len(), 5);
    }

    #[test]
    fn sanitize_clamps_opacity_and_slot_counts() {
        let mut cfg = ShortcutHaloConfig {
            active_profile: 99,
            profiles: vec![HaloProfile {
                name: " ".into(),
                size: HaloSize::Compact,
                icon_opacity: 10,
                flick_to_fire: false,
                always_show_labels: true,
                visible_slots: 0,
                slots: vec![HaloSlot::empty(99)],
            }],
        };
        cfg.sanitize();
        assert_eq!(cfg.active_profile, 0);
        assert_eq!(cfg.profiles[0].icon_opacity, 45);
        assert_eq!(cfg.profiles[0].slots.len(), 6);
        assert_eq!(cfg.profiles[0].visible_count(), 6);
        assert_eq!(cfg.profiles[0].slots[0].color_index, 9);
        assert_eq!(cfg.profiles[0].name, "Halo Profile");
    }

    #[test]
    fn shrinking_visible_root_count_preserves_hidden_slots() {
        let mut cfg = ShortcutHaloConfig::default();
        let orig_6 = cfg.active().slots[6].clone();
        let orig_7 = cfg.active().slots[7].clone();
        cfg.active_mut().set_slot_count(6);
        cfg.sanitize();
        assert_eq!(cfg.active().visible_count(), 6);
        assert_eq!(cfg.active().slots.len(), 8);
        cfg.active_mut().set_slot_count(8);
        assert_eq!(cfg.active().visible_count(), 8);
        assert_eq!(cfg.active().slots[6], orig_6);
        assert_eq!(cfg.active().slots[7], orig_7);
    }

    #[test]
    fn shortcut_halo_commands_have_no_default_key() {
        let snap = crate::shortcut_editor::snapshot();
        assert!(snap.entries.iter().any(|e| e.key == CMD_OPEN), "ui.shortcutHalo must be registered");
        assert!(snap.entries.iter().any(|e| e.key == CMD_SETTINGS), "ui.shortcutHalo.settings must be registered");
        assert_eq!(crate::shortcut_editor::default_command_shortcut(CMD_OPEN), None);
        assert_eq!(crate::shortcut_editor::default_command_shortcut(CMD_SETTINGS), None);
    }

    #[test]
    fn show_stays_open_when_secondary_viewport_is_focused() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        let center = pos2(400.0, 400.0);
        app.shortcut_halo.start_open(center, Some(center), None);
        app.shortcut_halo.anim = 1.0;
        let floating = egui::ViewportId::from_hash_of("shortcut_halo_floating_test");
        app.shortcut_halo.hold_active = true;
        app.shortcut_halo.hold_viewport = Some(floating);
        app.shortcut_halo.hold_keys.push(egui::Key::Q);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            viewport_id: floating,
            focused: true,
            events: vec![egui::Event::Key { key: egui::Key::Q, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        raw.viewports.insert(floating, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        ctx.run_ui(raw, |_| {}).textures_delta.clear();
        let mut main_raw = egui::RawInput { focused: false, ..Default::default() };
        main_raw.viewports.insert(floating, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        ctx.run_ui(main_raw, |ui| show(&mut app, ui)).textures_delta.clear();
        assert!(app.shortcut_halo.open, "ring must stay open while another app window has focus");
        assert!(app.shortcut_halo.hold_active, "hold must remain active while secondary viewport is focused");
    }

    #[test]
    fn picked_effects_keep_distinct_labels_and_resolve_icons() {
        crate::icons::register();
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        start_pick(&mut app, PickTarget::Root(0));
        assert!(intercept_pick_command(&mut app, "effect.dialog", &json!({ "effect": "threeD.extrude" }), Some("Extrude & Bevel…")));
        start_pick(&mut app, PickTarget::Root(1));
        assert!(intercept_pick_command(&mut app, "effect.dialog", &json!({ "effect": "threeD.revolve" }), Some("Revolve…")));
        let slots = &app.ui.shortcut_halo.active().slots;
        assert_eq!(slots[0].label, "Extrude & Bevel");
        assert_eq!(slots[1].label, "Revolve");
        assert_ne!(slots[0].label, slots[1].label);
        register_profile_icons(app.ui.shortcut_halo.active());
        assert!(resolve_icon(&slots[0].command, ToolIcons::Current).is_some());
        assert!(resolve_icon(&slots[1].command, ToolIcons::Current).is_some());
    }

    #[test]
    fn blank_label_falls_back_to_command_or_folder_name() {
        assert_eq!(fallback_slot_label(&HaloSlot::action("tool:pen", "", 0)), "Pen Tool");
        assert_eq!(fallback_slot_label(&HaloSlot::folder("Modify", 4, vec![])), "Folder");
        assert_eq!(fallback_slot_label(&HaloSlot::empty(0)), "Empty");
    }

    #[test]
    fn folder_icon_picker_has_100_unique_builtin_icons() {
        crate::icons::register();
        assert_eq!(FOLDER_ICON_CHOICES.len(), 100);
        let unique: std::collections::HashSet<&str> = FOLDER_ICON_CHOICES.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), 100, "folder icon IDs must be unique");
        let missing: Vec<&str> = FOLDER_ICON_CHOICES.iter().map(|(id, _)| *id).filter(|id| !has_icon(&IconId::new(id))).collect();
        assert!(missing.is_empty(), "missing registered icons: {missing:?}");
    }

    #[test]
    fn damaged_profile_deserializes_without_losing_valid_profiles_or_slots() {
        let raw = json!({
            "activeProfile": 0,
            "profiles": [
                {
                    "name": "Good",
                    "size": "compact",
                    "iconOpacity": 70,
                    "slots": [
                        { "label": "Pen", "command": "tool:pen", "colorIndex": 0 }
                    ]
                },
                {
                    "name": "Partial",
                    "size": "gigantic",
                    "iconOpacity": 300,
                    "slots": [
                        { "command": "object.group", "colorIndex": 5 },
                        { "label": "Valid", "command": "edit.undo", "colorIndex": 2 }
                    ]
                }
            ]
        });
        let cfg: ShortcutHaloConfig = serde_json::from_value(raw).expect("resilient deserialize");
        assert_eq!(cfg.profiles.len(), 2);
        assert_eq!(cfg.profiles[0].name, "Good");
        assert_eq!(cfg.profiles[0].slots[0].label, "Pen");
        assert_eq!(cfg.profiles[1].size, HaloSize::Standard);
        assert_eq!(cfg.profiles[1].icon_opacity, 100);
        assert_eq!(cfg.profiles[1].slots[0].label, "Group");
        assert_eq!(cfg.profiles[1].slots[1].label, "Valid");
    }

    #[test]
    fn pointer_moved_guard_ignores_stationary_edge_release() {
        let mut rt = Runtime::default();
        rt.start_open(pos2(120.0, 200.0), Some(pos2(10.0, 200.0)), None);
        assert!(!pointer_moved_since_open(&rt, pos2(10.0, 200.0)));
        assert!(!pointer_moved_since_open(&rt, pos2(14.0, 200.0)));
        assert!(pointer_moved_since_open(&rt, pos2(30.0, 200.0)));
    }

    #[test]
    fn focus_loss_clears_hold_state() {
        let mut rt = Runtime::default();
        rt.start_open(pos2(200.0, 200.0), Some(pos2(200.0, 200.0)), None);
        rt.hold_active = true;
        rt.hold_keys.push(egui::Key::Q);
        rt.clear_hold();
        assert!(!rt.hold_active);
        assert!(rt.hold_keys.is_empty());
    }

    #[test]
    fn parse_trigger_handles_plus_hold_and_double_press() {
        assert_eq!(keymap_key_to_egui(crate::shortcut_editor::parse_trigger("+").unwrap().chord().unwrap().key), Some(egui::Key::Plus));
        assert_eq!(keymap_key_to_egui(crate::shortcut_editor::parse_trigger("Hold Q").unwrap().chord().unwrap().key), Some(egui::Key::Q));
        assert_eq!(keymap_key_to_egui(crate::shortcut_editor::parse_trigger("Q Q").unwrap().chord().unwrap().key), Some(egui::Key::Q));
    }

    #[test]
    fn malformed_slot_preserves_subsequent_slot_positions() {
        let raw = json!({
            "activeProfile": 0,
            "profiles": [
                {
                    "name": "Indexed",
                    "slots": [
                        null,
                        { "label": "Pen", "command": "tool:pen", "colorIndex": 0 },
                        "bad",
                        { "label": "Group", "command": "object.group", "colorIndex": 5 }
                    ]
                }
            ]
        });
        let cfg: ShortcutHaloConfig = serde_json::from_value(raw).expect("resilient deserialize");
        let slots = &cfg.profiles[0].slots;
        assert_eq!(slots[0].label, "Empty");
        assert_eq!(slots[1].label, "Pen");
        assert_eq!(slots[2].label, "Empty");
        assert_eq!(slots[3].label, "Group");
    }

    fn ctx_with_pointer(pos: Option<Pos2>, focused: bool) -> egui::Context {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput { focused, ..Default::default() };
        if let Some(p) = pos {
            raw.events.push(egui::Event::PointerMoved(p));
        }
        ctx.run_ui(raw, |_| {}).textures_delta.clear();
        ctx
    }

    #[test]
    fn object_specific_picks_are_rejected_and_reusable_params_allowed() {
        assert!(is_object_specific_pick("text.editRange", &json!({ "id": 1, "start": 0, "end": 4, "insert": "hi" })));
        assert!(is_object_specific_pick("object.unlockAll", &json!({ "ids": [1, 2] })));
        assert!(is_object_specific_pick("intertwine.arrange", &json!({ "id": 1, "member": 0 })));
        assert!(is_object_specific_pick("artboard.delete", &json!({ "indices": [2] })));
        assert!(is_object_specific_pick("artboard.setProps", &json!({ "artboards": [{ "index": 0, "locked": true }] })));
        assert!(is_object_specific_pick("artboard.setProps", &json!({ "artboards": [{ "index": 0, "locked": false }] })));
        assert!(is_object_specific_pick("edit.paste", &json!({ "center": [10.0, 20.0], "artboardsAt": [10.0, 20.0] })));
        assert!(!is_object_specific_pick("plugin.dialog", &json!({ "id": "test.ui.filter" })));
        assert!(!is_object_specific_pick("object.align", &json!({ "horizontal": "center" })));
    }

    #[test]
    fn open_folder_miss_and_item_hit_in_resolve_flick_target() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        let mut profile = HaloProfile::default_vector_craft();
        // Ensure root sectors around the Modify folder (index 2) hold always-available actions.
        profile.slots[1] = HaloSlot::action("panel:layers", "Layers", 1);
        profile.slots[3] = HaloSlot::action("panel:properties", "Properties", 3);
        app.shortcut_halo.start_open(pos2(400.0, 400.0), Some(pos2(400.0, 400.0)), None);
        app.shortcut_halo.open_folder = Some(2);

        let m = profile.size.metrics();
        let f_deg = 2.0 * (360.0 / 8.0);
        let f_rad = angle_rad(f_deg);
        let f_center = app.shortcut_halo.center + vec2(f_rad.cos(), f_rad.sin()) * m.orbit;
        let (fan_r, spread, s_step) = subfolder_fan(m, 5);

        let mid_a = angle_rad(f_deg - spread * 0.5 + 0.5 * s_step);
        let between = f_center + vec2(mid_a.cos(), mid_a.sin()) * fan_r;
        let miss_ctx = ctx_with_pointer(Some(between), true);
        assert_eq!(resolve_flick_target(&app, &miss_ctx, &profile), None);

        let item_a = angle_rad(f_deg - spread * 0.5);
        let on_item = f_center + vec2(item_a.cos(), item_a.sin()) * fan_r;
        let hit_ctx = ctx_with_pointer(Some(on_item), true);
        assert_eq!(resolve_flick_target(&app, &hit_ctx, &profile), Some(("object.pathfinder.unite".to_owned(), "Unite".to_owned())));
    }

    #[test]
    fn shifted_edge_center_requires_pointer_on_item() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        let profile = HaloProfile::default_vector_craft();
        app.shortcut_halo.start_open(pos2(120.0, 200.0), Some(pos2(10.0, 200.0)), None);
        let nudge_ctx = ctx_with_pointer(Some(pos2(16.0, 200.0)), true);
        assert_eq!(resolve_flick_target(&app, &nudge_ctx, &profile), None);

        let export_rad = angle_rad(6.0 * (360.0 / 8.0));
        let export_pos = app.shortcut_halo.center + vec2(export_rad.cos(), export_rad.sin()) * profile.size.metrics().orbit;
        let on_export_ctx = ctx_with_pointer(Some(export_pos), true);
        assert_eq!(resolve_flick_target(&app, &on_export_ctx, &profile), Some(("file.exportForScreens".to_owned(), "Export".to_owned())));
    }

    #[test]
    fn show_without_focus_clears_hold_and_closes() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        let profile = app.ui.shortcut_halo.active().clone();
        let center = pos2(400.0, 400.0);
        app.shortcut_halo.start_open(center, Some(center), None);
        app.shortcut_halo.anim = 1.0;
        app.shortcut_halo.hold_active = true;
        app.shortcut_halo.hold_keys.push(egui::Key::Q);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput { focused: false, ..Default::default() };
        let top_pos = center + vec2(0.0, -profile.size.metrics().orbit);
        raw.events.push(egui::Event::PointerMoved(top_pos));
        ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
        assert!(!app.shortcut_halo.hold_active);
        assert!(app.shortcut_halo.hold_keys.is_empty());
        assert!(!app.shortcut_halo.open);
    }

    #[test]
    fn folder_reorder_cancels_pending_pick() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        start_pick(&mut app, PickTarget::SubItem(2, 0));
        assert!(app.shortcut_halo.pick_target.is_some());
        let updated = reorder_halo_slot(&mut app, Some(2), 0, 2);
        assert!(updated.is_some());
        assert_eq!(app.shortcut_halo.pick_target, None);
    }

    #[test]
    fn opt_bool_rejects_string_open_param() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        assert!(command(&mut app, CMD_OPEN, &json!({ "open": "false" })).unwrap().is_err());
        assert!(!app.shortcut_halo.open);
        assert!(command(&mut app, CMD_SETTINGS, &json!({ "open": "false" })).unwrap().is_err());
    }

    #[test]
    fn point_hits_halo_matches_animated_interaction_rect() {
        let mut rt = Runtime::default();
        let profile = HaloProfile::default_vector_craft();
        rt.start_open(pos2(400.0, 400.0), Some(pos2(400.0, 400.0)), None);
        rt.anim = 1.0;
        let m = profile.size.metrics();
        // Standard node_r is 19.0: corner (18, 18) is outside radius 23 but inside the 38x38 interaction rect.
        let root_center = rt.center + vec2(0.0, -m.orbit);
        assert!(point_hits_halo(&rt, &profile, root_center + vec2(18.0, 18.0)));
        assert!(!point_hits_halo(&rt, &profile, root_center + vec2(25.0, 0.0)));
    }

    #[test]
    fn note_key_open_tracks_focused_secondary_viewport_and_fired_chord() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        app.ui.shortcut_halo.active_mut().flick_to_fire = true;
        let center = pos2(400.0, 400.0);
        app.shortcut_halo.start_open(center, Some(center), None);
        let floating = egui::ViewportId::from_hash_of("shortcut_halo_note_key_open_floating");
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            focused: false,
            events: vec![
                egui::Event::Key { key: egui::Key::Q, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
                egui::Event::Key { key: egui::Key::W, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
            ],
            ..Default::default()
        };
        raw.viewports.insert(floating, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        let chord = craft::keymap::Chord::plain(craft::keymap::Key::Q);
        ctx.run_ui(raw, |ui| note_key_open(&mut app, ui.ctx(), craft::keymap::Mods::default(), Some(chord))).textures_delta.clear();
        assert_eq!(app.shortcut_halo.hold_viewport, Some(floating));
        assert_eq!(app.shortcut_halo.hold_keys, vec![egui::Key::Q]);
    }

    #[test]
    fn moving_a_slot_while_label_is_focused_keeps_labels_with_their_slots() {
        let mut app = VectorcraftApp::new(Default::default(), Default::default());
        app.shortcut_halo.settings_folder_idx = None;
        app.shortcut_halo.settings_sel_idx = 0;
        let first_before = app.ui.shortcut_halo.active().slots[0].label.clone();
        let second_before = app.ui.shortcut_halo.active().slots[1].label.clone();
        assert_ne!(first_before, second_before);

        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 500.0))), ..Default::default() };
        let mut move_right_pos = Pos2::ZERO;
        let mut label_pos = Pos2::ZERO;
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| show_panel(&mut app, ui));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                for (_, node) in update.nodes {
                    if node.role() == egui::Role::TextInput
                        && node.label() == Some("Label")
                        && let Some(b) = node.bounds()
                    {
                        label_pos = pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                    }
                    if node.role() == egui::Role::Button
                        && node.label() == Some("Move Right")
                        && let Some(b) = node.bounds()
                    {
                        move_right_pos = pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                    }
                }
            }
        }
        assert!(label_pos != Pos2::ZERO && move_right_pos != Pos2::ZERO);
        let mut click = |at: Pos2| {
            let mut r1 = raw.clone();
            r1.events = vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
            ];
            ctx.run_ui(r1, |ui| show_panel(&mut app, ui)).textures_delta.clear();
            let mut r2 = raw.clone();
            r2.events =
                vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }];
            ctx.run_ui(r2, |ui| show_panel(&mut app, ui)).textures_delta.clear();
        };
        click(label_pos);
        click(move_right_pos);
        ctx.run_ui(raw, |ui| show_panel(&mut app, ui)).textures_delta.clear();
        assert_eq!(app.ui.shortcut_halo.active().slots[0].label, second_before);
        assert_eq!(app.ui.shortcut_halo.active().slots[1].label, first_before);
    }
}
