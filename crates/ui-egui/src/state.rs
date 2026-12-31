//! Serializable UI state (read and driven by the control channel).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use craft::behavior::canvas::{CanvasView, ZoomFloor, ZoomScheme};
use craft::behavior::selection::Selection;
use craft::ui::canvas::ViewRequest;
use craft::ui::dialog::DialogId;
use craft::ui::shell::{RecentView, ScreenMode};
use craft_geom::Point;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vectorcraft_engine::doc::CanvasKind;

use crate::panel_docking::FloatRect;
use crate::theme::Brightness;

/// Reads each floating panel record independently, drops those with no usable rect and treats a non-object field as empty.
fn deserialize_float_rects<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, FloatRect>, D::Error> {
    let Value::Object(records) = Value::deserialize(deserializer)? else {
        return Ok(BTreeMap::new());
    };
    let usable = |record| serde_json::from_value(record).ok().filter(|saved: &FloatRect| saved.rect().is_some());
    Ok(records.into_iter().filter_map(|(panel, record)| usable(record).map(|saved| (panel, saved))).collect())
}

/// Read the saved Home view, using the list for unknown values.
fn deserialize_home_view<'de, D: serde::Deserializer<'de>>(d: D) -> Result<RecentView, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or(RecentView::List))
}

/// A one-shot Image Trace Ignore Color sampler, bound to the unchanged selected source.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceIgnoreSampler {
    pub doc: u64,
    pub target: vectorcraft_doc::NodeId,
    pub revision: u64,
    pub back: String,
}

/// A Brush Options Key Color click, owned by its dialog and document until release or cancel.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushKeyColorPick {
    pub doc: u64,
    pub back: String,
    /// The Brush Options dialog the picked colour goes back to.
    pub dialog: DialogId,
}

/// How the canvas moves to a view the app set: eased from where it was, or at once.
#[derive(Clone, Copy, Debug)]
pub enum ViewMove {
    /// The canvas eases from this view to the new one (Animated Zoom).
    Ease(CanvasView),
    /// The canvas jumps to the new view.
    Jump,
}

/// Rearrange for selected artboards, confirmed and waiting for the click on the canvas that places
/// the grid's top-left: the document (`DocState::uid`) and the tool it was confirmed in, and the
/// `artboard.rearrange` parameters, `indices` included, with the `Artboard::id` of each listed
/// artboard (`ids`), so a placement whose artboards moved in the list or were removed is dropped.
/// `armed` is false until the canvas has seen one frame of it, so the Enter that confirmed the
/// dialog does not also place the artboards.
#[derive(Clone, Debug)]
pub struct RearrangePlacement {
    pub doc: u64,
    pub reverts: u64,
    pub tool: String,
    pub params: Value,
    pub ids: Vec<u32>,
    pub armed: bool,
}

/// Per-document view (camera).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct View {
    #[serde(skip, default = "next_view_id")]
    pub(crate) runtime_id: u64,
    /// The zoom (1.0 = 100%): points of the screen per document point, counted before
    /// Preferences › User Interface › UI Scaling, which scales the interface and not the art.
    /// [`Self::canvas`] gives the zoom in the interface's points.
    pub zoom: f64,
    /// Document point at the centre of the canvas.
    pub center: Point,
    /// False until the view was fitted to the artboard on first display.
    pub fitted: bool,
    /// View rotation in degrees (Rotate View tool).
    pub rotation: f64,
    /// The artboard the status bar's navigator is on (an index): Fit Artboard in Window and Actual
    /// Size show it.
    #[serde(default)]
    pub artboard: usize,
    /// View › Outline: the document's art is drawn as outlines. Each document has its own, and a
    /// document opens in Preview.
    #[serde(default)]
    pub outline: bool,
    /// The document's canvas kind when this view was last drawn, or, for a view not drawn yet, the
    /// kind the document had when the view was made ([`Self::of`]) or the one a saved view's zoom was
    /// clamped for ([`Self::saved`]).
    #[serde(skip)]
    pub(crate) shown_canvas: Option<CanvasKind>,
    /// The density of the display the view was last shown on ([`crate::Services::screen_ppi`]),
    /// which its zoom percentage counts from with Display Print Size at 100% Zoom; `None` until
    /// the view was first shown ([`crate::VectorcraftApp::settle_screen_ppi`]).
    #[serde(skip)]
    pub(crate) shown_ppi: Option<crate::ScreenPpi>,
    /// The zoom a fit to the window, or the document's saved view, gave the view. While the view
    /// still has it, the first reading of its display leaves the zoom alone; a zoom chosen as a
    /// percentage keeps its percentage then ([`crate::VectorcraftApp::settle_screen_ppi`]).
    #[serde(skip)]
    pub(crate) fit_zoom: Option<f64>,
    /// The fit that gave [`Self::fit_zoom`] was made while the view's display was being read: the
    /// view counts from the last reading meanwhile, and the reading, when it comes, leaves the zoom
    /// alone while the view still has it.
    #[serde(skip)]
    pub(crate) fit_unread: bool,
    /// The canvas on screen, inside the rulers, as the last pass laid it out (screen points).
    #[serde(skip, default = "no_rect")]
    pub rect: egui::Rect,
    /// A view command or placement the canvas runs on its next pass, with the document area it
    /// fits when the command fits one.
    #[serde(skip)]
    pub request: Option<(ViewRequest, Option<craft_geom::Rect>)>,
    /// How the canvas reaches the view the app last set ([`Self::set_canvas`] callers).
    #[serde(skip)]
    pub moved: Option<ViewMove>,
    /// What the canvas's last pan left to move ([`crate::canvas::PanRest`]). Temporary, removed with the craft-libs pin
    /// bump that brings in storytold/craft-libs#5411.
    #[serde(skip)]
    pub(crate) pan_rest: Option<crate::canvas::PanRest>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            runtime_id: next_view_id(),
            zoom: 1.0,
            center: Point::new(306.0, 396.0),
            fitted: false,
            rotation: 0.0,
            artboard: 0,
            outline: false,
            shown_canvas: None,
            shown_ppi: None,
            fit_zoom: None,
            fit_unread: false,
            rect: egui::Rect::NOTHING,
            request: None,
            moved: None,
            pan_rest: None,
        }
    }
}

fn next_view_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl View {
    pub(crate) fn copy_for_window(&self) -> Self {
        Self { runtime_id: next_view_id(), ..*self }
    }

    /// The view a document opens at: the one it was saved with, else fitted on first display, on
    /// the artboard the opened file names as its active one ([`vectorcraft_doc::Document::opened_artboard`]),
    /// else the first.
    pub fn of(st: &vectorcraft_engine::DocState) -> Self {
        let artboard = st.doc.opened_artboard.and_then(|id| st.doc.artboards.iter().position(|a| a.id == id)).unwrap_or(0);
        let view = st.view.as_ref().and_then(|v| Self::saved_for(v, st.doc.canvas, st.doc.is_large_canvas())).unwrap_or_default();
        Self { artboard, shown_canvas: Some(st.doc.canvas), ..view }
    }

    /// The view `v` saved (the one a document was saved with, or a View → New View… one), within
    /// the zoom range of `canvas`; `None` when the canvas can't show it (a zoom or centre that isn't
    /// finite, a zoom of 0 or less).
    pub fn saved(v: &vectorcraft_engine::doc::SavedView, canvas: CanvasKind) -> Option<Self> {
        Self::saved_for(v, canvas, false)
    }

    /// [`Self::saved`] accounting for whether a standard canvas is in Large Canvas mode.
    pub fn saved_for(v: &vectorcraft_engine::doc::SavedView, canvas: CanvasKind, large: bool) -> Option<Self> {
        let zoom = canvas.clamp_zoom_for(v.zoom, large);
        v.is_usable().then(|| Self {
            zoom,
            fit_zoom: Some(zoom),
            center: v.center,
            fitted: true,
            rotation: if v.rotation.is_finite() { v.rotation } else { 0.0 },
            shown_canvas: Some(canvas),
            ..Self::default()
        })
    }

    /// The view as the canvas shows it in `area` while the interface is zoomed by `ui_scaling`
    /// (Preferences › User Interface › UI Scaling): the zoom counts the interface's points, so a
    /// document point covers the same device pixels at every UI Scaling.
    pub fn canvas(&self, ui_scaling: f32, area: egui::Rect) -> CanvasView {
        CanvasView::new(area, self.center, self.zoom / f64::from(ui_scaling)).rotation(self.rotation)
    }

    /// Takes the view the canvas reports back, the inverse of [`Self::canvas`].
    pub fn set_canvas(&mut self, view: &CanvasView, ui_scaling: f32) {
        self.center = view.center;
        self.zoom = Self::zoom_of_canvas(view, ui_scaling);
        self.rotation = view.rotation;
        self.rect = view.rect;
    }

    /// The zoom [`Self::zoom`] holds for the canvas view `view` at `ui_scaling`, the inverse of the
    /// zoom in [`Self::canvas`]: the zoom `view.setZoom` and the View menu set and the status bar shows.
    pub fn zoom_of_canvas(view: &CanvasView, ui_scaling: f32) -> f64 {
        view.zoom * f64::from(ui_scaling)
    }

    /// Whether the view still has `zoom`, which it had before the canvas showed it. A pass through [`Self::canvas`] and
    /// [`Self::set_canvas`] at some UI Scalings rounds the zoom's last digits.
    pub(crate) fn has_zoom(&self, zoom: f64) -> bool {
        (self.zoom - zoom).abs() <= 1e-12 * self.zoom.abs().max(zoom.abs())
    }
}

/// The status bar's angle menu and View › Rotate View list these preset view angles, each as
/// (label, degrees clockwise on screen).
pub const ROTATE_VIEW_ANGLES: [(&str, f64); 12] = [
    ("0°", 0.0),
    ("15°", 15.0),
    ("30°", 30.0),
    ("45°", 45.0),
    ("60°", 60.0),
    ("90°", 90.0),
    ("180°", 180.0),
    ("-15°", -15.0),
    ("-30°", -30.0),
    ("-45°", -45.0),
    ("-60°", -60.0),
    ("-90°", -90.0),
];

/// Screen points in an inch when the system reports no physical size for the display: the
/// reference density that display scaling is set against (a CSS inch).
pub const REFERENCE_PPI: f64 = 96.0;

/// The pixel densities a measured display may have, in pixels per inch, before the display scale
/// divides them into screen points. A size outside them is a wrong report (a projector or
/// television that gives its aspect ratio as its size, or none).
pub const SCREEN_PPI_RANGE: std::ops::RangeInclusive<f64> = 30.0..=1000.0;

/// The screen points one inch takes at 100% zoom: `None` with Preferences › General › Display
/// Print Size at 100% Zoom off, else the measured density of the display (`screen_ppi`,
/// [`crate::Services::screen_ppi`]), or [`REFERENCE_PPI`] when the display has none. A measured
/// density is taken when it is finite and positive: the host checks the display's pixels against
/// [`SCREEN_PPI_RANGE`] before the display scale divides them into points, so a point density can
/// fall outside that range.
pub fn print_ppi(display_print_size: bool, screen_ppi: Option<f64>) -> Option<f64> {
    display_print_size.then(|| screen_ppi.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(REFERENCE_PPI))
}

/// Document zoom at 100% in the status bar: one screen point per document point, or with
/// Preferences › General › Display Print Size at 100% Zoom ([`print_ppi`] `Some`), one document
/// inch (72 pt) in an inch of the screen, `print` screen points.
pub fn zoom_baseline(print: Option<f64>) -> f64 {
    print.map_or(1.0, |ppi| ppi / 72.0)
}

/// Large Canvas zoom stops from 0.31% to 64000%.
pub const LARGE_CANVAS_RUNGS: &[f64] = &[
    0.00313, 0.00417, 0.00625, 0.00833, 0.0125, 0.01667, 0.025, 0.0313, 0.0417, 0.0625, 0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1.0, 1.5,
    2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 128.0, 256.0, 640.0,
];

/// Large Canvas zoom scheme: floor at 0.31% (0.00313).
pub fn large_canvas_scheme() -> ZoomScheme {
    let mut s = ZoomScheme::ILLUSTRATOR;
    s.rungs = LARGE_CANVAS_RUNGS;
    s.floor = ZoomFloor::Fixed(0.00313);
    s
}

/// The zoom stops with 100% at [`zoom_baseline`]: the scheme the status bar, the zoom
/// commands and the canvas step through.
pub fn zoom_stops(print: Option<f64>, large: bool) -> ZoomScheme {
    let scheme = if large { large_canvas_scheme() } else { ZoomScheme::ILLUSTRATOR };
    scheme.with_hundred(zoom_baseline(print))
}

/// The zoom stops of an infinite canvas, lowest first: a standard canvas's stops, with more below
/// 3.13% down to [`CanvasKind::zoom_range`]'s least zoom and more above 64,000% up to its greatest.
const INFINITE_RUNGS: [f64; 46] = [
    0.000001, 0.000002, 0.000005, 0.00001, 0.00002, 0.00005, 0.0001, 0.0002, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.0156, 0.0313, 0.0417, 0.0625,
    0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 128.0, 256.0, 640.0,
    1280.0, 2560.0, 6400.0, 12800.0, 25600.0, 100000.0,
];

/// The zoom scheme of `canvas` in scheme units (100% at 1): the reference stops and range for a
/// standard canvas, [`large_canvas_scheme`] for a Large Canvas standard document, or
/// [`INFINITE_RUNGS`] and [`CanvasKind::zoom_range`] for an infinite one.
pub fn canvas_zoom_scheme_for(canvas: CanvasKind, large: bool) -> ZoomScheme {
    match canvas {
        CanvasKind::Standard if large => large_canvas_scheme(),
        CanvasKind::Standard => ZoomScheme::ILLUSTRATOR,
        CanvasKind::Infinite => {
            let (min, max) = canvas.zoom_range();
            ZoomScheme::new(&INFINITE_RUNGS, craft::behavior::canvas::ZoomFloor::Fixed(min), max)
        }
    }
}

/// The zoom stops of a document on `canvas` in the percent the status bar shows, lowest first.
pub fn zoom_stop_percents_for(canvas: CanvasKind, large: bool) -> impl DoubleEndedIterator<Item = f64> {
    let rungs: &'static [f64] = match canvas {
        CanvasKind::Standard if large => LARGE_CANVAS_RUNGS,
        CanvasKind::Standard => zoom_stops(None, false).rungs,
        CanvasKind::Infinite => &INFINITE_RUNGS,
    };
    rungs.iter().map(|rung| rung * 100.0)
}

/// The zoom `z` as the status bar shows it, in percent of [`zoom_baseline`].
pub fn zoom_display_percent(z: f64, print: Option<f64>) -> f64 {
    zoom_stops(print, false).percent(z)
}

/// The zoom the status bar's `pct` stands for.
pub fn zoom_from_display_percent(pct: f64, print: Option<f64>) -> f64 {
    zoom_stops(print, false).device(pct)
}

/// The zoom stop after `z`, up or down, within `canvas`'s zoom range. The range has a fixed floor,
/// so the document's size does not enter. The stops count from [`zoom_baseline`]`(print)`; past the
/// last stop in that direction, the zoom stays where it is.
pub fn next_zoom(z: f64, up: bool, print: Option<f64>, canvas: CanvasKind, large: bool) -> f64 {
    let (min, max) = canvas.zoom_range_for(large);
    let stop = canvas_zoom_scheme_for(canvas, large)
        .with_hundred(zoom_baseline(print))
        .step(z, if up { 1 } else { -1 }, craft_geom::Size::ZERO)
        .clamp(min, max);
    if up { stop.max(z) } else { stop.min(z) }
}

/// Format zoom labels for document tab and window titles, the status bar's Zoom Presets menu,
/// and the Info panel's Zoom readout with up to 2 decimals and no trailing zeros.
/// A zoom below 1% (an infinite canvas zooms out to 0.0001%) keeps three significant digits, so it never reads 0%.
pub fn zoom_label(z: f64, print: Option<f64>) -> String {
    let pct = zoom_display_percent(z, print);
    let decimals = if pct > 0.0 && pct < 1.0 { (2 - pct.log10().floor() as i32).clamp(2, 9) as usize } else { 2 };
    let s = format!("{pct:.decimals$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockTab {
    #[default]
    Properties,
    Layers,
    Libraries,
}

impl DockTab {
    /// The tab's panel id (`window.panel`), English label and icon (when the dock is collapsed).
    pub fn info(self) -> (&'static str, &'static str, &'static str) {
        match self {
            DockTab::Properties => ("properties", "Properties", "dc-options"),
            DockTab::Layers => ("layers", "Layers", "layers"),
            DockTab::Libraries => ("libraries", "Libraries", "library"),
        }
    }

    pub const ALL: [DockTab; 3] = [DockTab::Properties, DockTab::Layers, DockTab::Libraries];

    /// The tab whose panel id is `id`.
    pub fn from_id(id: &str) -> Option<DockTab> {
        DockTab::ALL.into_iter().find(|t| t.info().0 == id)
    }
}

/// Every panel `window.panel` shows, as (id, English label): the dock tabs, then the icon panels.
pub fn all_panels() -> impl Iterator<Item = (&'static str, &'static str)> {
    let tabs = DockTab::ALL.into_iter().map(|t| (t.info().0, t.info().1));
    tabs.chain(ICON_PANELS.iter().map(|&(id, label, _)| (id, label)))
}

/// Panel `id`'s id, English label and icon if it can live in the icon column: an icon panel, or
/// one of the tabbed group's panels dropped there.
pub fn rail_panel(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    ICON_PANELS.iter().find(|entry| entry.0 == id).copied().or_else(|| DockTab::from_id(id).map(DockTab::info))
}

/// Panels that live as collapsed icons in the dock (Essentials Classic).
pub const ICON_PANELS: &[(&str, &str, &str)] = &[
    (crate::panels::properties::QUICK_ACTIONS_ID, "Quick Actions", "dc-actions"),
    ("color", "Color", "palette"),
    ("colorGuide", "Color Guide", "dc-color-guide"),
    ("swatches", "Swatches", "dc-swatches-panel"),
    (crate::panels::swatch_strip::ID, "Swatch Strip", crate::panels::swatch_strip::ICON),
    ("brushes", "Brushes", "dc-paintbrush"),
    ("symbols", "Symbols", crate::panels::symbols::ICON),
    ("patternOptions", "Pattern Options", "dc-pattern-panel"),
    (crate::panels::repeater::ID, "Repeater", "dc-repeater-panel"),
    ("stroke", "Stroke", "dc-stroke"),
    ("gradient", "Gradient", "dc-gradient"),
    ("transparency", "Transparency", "dc-transparency"),
    ("appearance", "Appearance", "dc-appearance"),
    ("graphicStyles", "Graphic Styles", "dc-graphic-styles"),
    ("artboards", "Artboards", "dc-artboards"),
    ("transform", "Transform", "dc-transform-panel"),
    (crate::panels::path_length::ID, "Path Length", "ruler"),
    ("align", "Align", "dc-align"),
    ("pathfinder", "Pathfinder", "dc-pathfinder"),
    (crate::panels::blend::ID, "Blend", "dc-blend"),
    ("character", "Character", "dc-character-panel"),
    ("paragraph", "Paragraph", "pilcrow"),
    ("glyphs", "Glyphs", "dc-glyphs-panel"),
    #[cfg(not(target_arch = "wasm32"))]
    (crate::panels::FONTS_ID, "Fonts", "dc-fonts-panel"),
    ("charStyles", "Character Styles", "dc-char-styles-panel"),
    ("openType", "OpenType", "dc-touch-type"),
    ("paraStyles", "Paragraph Styles", "pilcrow"),
    ("tabs", "Tabs", "dc-tabs-panel"),
    ("history", "History", "history"),
    ("actions", "Actions", "dc-actions"),
    (crate::panels::action_studio::ID, "Action Studio", "dc-action-studio"),
    ("info", "Info", "info"),
    ("docInfo", "Document Info", "dc-list-view"),
    ("navigator", "Navigator", "dc-navigator"),
    ("separations", "Separations Preview", "dc-separations"),
    ("imageTrace", "Image Trace", "image"),
    (crate::panels::concept_vector::ID, "Concept to Vector", "sparkles"),
    ("magicWand", "Magic Wand", "dc-magic-wand"),
    (crate::panels::find_replace_art::ID, "Advanced Find & Replace Art", "dc-find-replace-art"),
    (crate::panels::search_replace::ID, "Advanced Search & Replace", "dc-find-replace-art"),
    (crate::panels::mockup::ID, "Mockup", "image"),
    (crate::panels::flattener_preview::ID, "Flattener Preview", "eye"),
    ("attributes", "Attributes", "settings"),
    (crate::panels::svg_interactivity::ID, "SVG Interactivity", "dc-svg-interactivity"),
    (crate::panels::svg_source::ID, "SVG Source", "dc-svg-source"),
    ("colorThemes", "Color Themes", "sun"),
    (crate::panels::color_wheel::ID, "Color Wheel", "circle"),
    (crate::panels::links::ID, "Links", "link"),
    (crate::panels::preflight::ID, "Production Preflight", "dc-list-view"),
    (crate::panels::asset_export::ID, "Asset Export", "dc-asset-export-panel"),
    (crate::panels::css_properties::ID, "CSS Properties", "globe"),
    (crate::panels::three_d::ID, "3D and Materials", "dc-cube"),
    (crate::panels::variables::ID, "Variables", "dc-variables-panel"),
    (crate::panels::script_console::ID, "Script Console", "dc-script-console"),
    (crate::panels::learn::ID, "Learn", "graduation-cap"),
    (crate::panels::discover::ID, "VectorCraft Help…", "search"),
    (crate::panels::retype::ID, "Retype", "dc-retype"),
    (crate::addons::cleanup::ID, "Artwork Cleanup", "sparkles"),
    (crate::addons::color::ID, "Color Effects", "sun"),
    (crate::addons::packaging::ID, "Fold Lines", "scissors"),
    (crate::addons::packaging::preview::ID, "Fold Preview", "dc-cube"),
    (crate::addons::pathtools::ID, "Anchor Inspector", "dc-anchor-smooth"),
    (crate::addons::pathtools::shape::ID, "Parametric Shape", "dc-parametric-shape"),
    (crate::addons::pathtools::parallel_offset::ID, "Parallel Offset", "dc-parallel-offset"),
    (crate::addons::pen::ID, "Smart Pen", "dc-smart-pen"),
    (crate::addons::units::ID, "Unit Converter", "ruler"),
];

/// Groups of icon panels separated by dividers in the collapsed column.
///
/// This, not [`ICON_PANELS`], is what the collapsed column draws: a panel listed there but in
/// no group can be opened from the Window menu and `window.panel`, but never appears as an
/// icon. A panel that belongs in the column needs a row here as well as its entry above.
pub const ICON_PANEL_GROUPS: &[&[&str]] = &[
    &["color", "colorGuide"],
    &["swatches", "brushes", "symbols", "patternOptions"],
    &["stroke", "gradient", "transparency"],
    &["appearance", "graphicStyles", "attributes"],
    &["artboards"],
    &["transform", "align", "pathfinder"],
    &["character", "paragraph", "glyphs"],
    &["history", "actions", "actionStudio", "info", "navigator"],
    &["variables"],
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewFlags {
    pub rulers: bool,
    /// View › Rulers › Show Video Rulers: while the rulers show, they count the active artboard in
    /// video pixels, honouring its Video Ruler Pixel Aspect Ratio.
    #[serde(default)]
    pub video_rulers: bool,
    pub grid: bool,
    pub guides: bool,
    pub smart_guides: bool,
    pub bounding_box: bool,
    pub pixel_preview: bool,
    pub snap_to_grid: bool,
    pub snap_to_point: bool,
    pub artboards: bool,
    pub edges: bool,
    /// View → Trim View: hide everything outside the artboards.
    pub trim_view: bool,
    /// View → Hide/Show Corner Widget (live corner widgets on rectangles).
    pub corner_widgets: bool,
    /// The Control bar's Hide/Show Shape Widgets with a shape tool: selected live shapes' corner, pie
    /// and side widgets with the Selection tool and the shape tools.
    #[serde(default = "yes")]
    pub shape_widgets: bool,
    /// View → Snap to Pixel.
    pub snap_to_pixel: bool,
    /// View → Snap to Glyph.
    #[serde(default)]
    pub snap_to_glyph: bool,
    /// View → Show/Hide Text Threads.
    pub text_threads: bool,
    /// View → Show/Hide Gradient Annotator.
    pub gradient_annotator: bool,
    /// View → Show/Hide Live Paint Gaps: draw the gaps of the selected Live Paint groups in their Gap
    /// Preview Color.
    #[serde(default)]
    pub live_paint_gaps: bool,
    /// View → Show/Hide Curvature Comb: draw the curvature comb of the selected paths.
    #[serde(default)]
    pub curvature_comb: bool,
    /// View → Show/Hide Font Metric Guides: draw the font metrics of Create Font on the glyph artboards.
    #[serde(default)]
    pub font_metric_guides: bool,
    /// View → Show/Hide Object Centers: mark the centers of the objects that show one, selected or not.
    #[serde(default)]
    pub object_centers: bool,
    /// Type → Show Hidden Characters.
    pub hidden_chars: bool,
    /// Edit › Spelling › Auto Spell Check: a red underline under the words of the type its
    /// dictionaries don't know.
    #[serde(default)]
    pub auto_spell_check: bool,
    /// View → Hide/Show Template: template layers drawn (dimmed) or left out of the canvas.
    #[serde(default = "yes")]
    pub templates: bool,
}

impl Default for ViewFlags {
    fn default() -> Self {
        Self {
            rulers: false,
            video_rulers: false,
            grid: false,
            guides: true,
            smart_guides: true,
            bounding_box: true,
            pixel_preview: false,
            snap_to_grid: false,
            snap_to_point: true,
            artboards: true,
            edges: true,
            trim_view: false,
            corner_widgets: true,
            shape_widgets: true,
            snap_to_pixel: false,
            snap_to_glyph: false,
            text_threads: true,
            gradient_annotator: true,
            live_paint_gaps: false,
            curvature_comb: false,
            font_metric_guides: false,
            object_centers: false,
            hidden_chars: false,
            auto_spell_check: false,
            templates: true,
        }
    }
}

impl ViewFlags {
    /// Whether the ruler guides and guide paths draw: View › Show Guides, unless Trim View hides
    /// them while it is on (#8363). `guides` keeps the choice, so they come back as they were.
    pub fn guides_shown(&self) -> bool {
        self.guides && !self.trim_view
    }

    /// Whether the grid draws: View › Show Grid, unless Trim View hides it while it is on (#8363).
    pub fn grid_shown(&self) -> bool {
        self.grid && !self.trim_view
    }
}

/// The last Replace Font request whose warning the status bar shows, to refresh it as the
/// document changes.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplaceFontWarning {
    pub document_uid: u64,
    pub revision: u64,
    pub request: serde_json::Value,
    pub selection: Option<Vec<u64>>,
    pub text: String,
    pub styles: Vec<(String, String)>,
}

/// A misspelled word right-clicked on the canvas ([`UiState::context_spelling`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ContextSpelling {
    /// The document's `uid`.
    pub uid: u64,
    /// The type object.
    pub id: vectorcraft_doc::NodeId,
    /// The word's bytes in the object's plain text, which `text.editRange` replaces.
    pub start: usize,
    pub end: usize,
    pub word: String,
    /// What the dictionary of the word's language suggests instead, best first.
    pub suggestions: Vec<String>,
}

/// The main window as saved in the UI preferences through 0.24.1. Positions are desktop pixels.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct LegacyWindow {
    pub pos: Option<[i32; 2]>,
    pub size: [f32; 2],
    #[serde(default)]
    pub maximized: bool,
}

/// Two states are equal when they save the same: the settings store writes only a changed saved form,
/// and the panels' session state is no change to save.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// The interface language older versions saved here (`ja`, `cs`…). It now lives in the
    /// `interfaceLanguage` preference, which [`crate::prefs_dialog::restore`] carries it over to;
    /// it is never written back.
    #[serde(rename = "language", skip_serializing)]
    pub legacy_language: Option<String>,
    /// Used until the shared window store has recorded the main window.
    #[serde(rename = "window", skip_serializing)]
    pub legacy_window: Option<LegacyWindow>,
    /// No interface state was saved before this start, or the user had seen every entry before the window got a new
    /// graphics context, so nothing in the app is news to the user ([`crate::whats_new::show`]). Never written, and false in a state read from a file.
    #[serde(default, skip)]
    pub(crate) first_start: bool,
    pub brightness: Brightness,
    /// The panel arrangement: docks, floating windows, closed panels and where each goes back. One
    /// `Arc` the dock area keeps across frames; writers change it through `Arc::make_mut`.
    #[serde(rename = "dock")]
    pub dock_workspace: std::sync::Arc<craft::behavior::dock::Workspace<String>>,
    /// Each panel's last floating rect in main-window points and its native placement if it floated in an OS window.
    #[serde(default, deserialize_with = "deserialize_float_rects", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) float_rects: BTreeMap<String, FloatRect>,
    /// The tool each slot of the Tools panel showed last.
    pub tools_last_used: craft::ui::rails::LastUsed<String>,
    /// By a tool rail's panel: the strips torn off it that closed when it was hidden, which come
    /// back when it shows again ([`crate::toolbar::strips_follow`]).
    #[serde(default)]
    pub strips_hidden_with: std::collections::BTreeMap<String, Vec<String>>,
    /// The saved workspaces, the current one and the changes made in each since it was saved.
    pub workspaces: crate::workspaces::Workspaces,
    /// Identity of the current workspace opening in this window. Replaced on transitions,
    /// including New Workspace; held dialogs detect leaving and returning between frames.
    #[serde(skip)]
    pub(crate) workspace_transition: std::sync::Arc<()>,
    /// The last save, rename or change of units of each workspace in this window. A script's
    /// change to a workspace the person changed so while it ran is left out
    /// ([`crate::workspaces::apply_script_changes`]).
    #[serde(skip)]
    pub(crate) workspace_saves: crate::workspaces::Saves,
    /// The units the current workspace uses in place of Preferences ▸ Units (Window ▸ Workspace ▸
    /// Workspace Options…); the session reads them ([`crate::workspaces::sync_units`]).
    #[serde(skip_serializing_if = "vectorcraft_engine::units::UnitOverrides::is_empty")]
    pub workspace_units: vectorcraft_engine::units::UnitOverrides,
    /// The panel fields of files from before the shared dock: read once to build
    /// [`Self::dock_workspace`] ([`crate::layout_migration::migrate_ui`]), never written.
    #[serde(flatten)]
    pub legacy: LegacyDock,
    /// Icon panel currently popped out of the collapsed column (also `properties`, `layers` or
    /// `libraries` while the dock is collapsed).
    pub open_panel: Option<String>,
    /// The panel a row's link opened as a popup (the Appearance panel's Stroke:, Character:,
    /// Opacity:…): it shows beside the Appearance panel at the clicked row until a press outside
    /// it, Escape, or the panel showing elsewhere puts it away.
    #[serde(skip)]
    pub transient_panel: Option<String>,
    /// The Appearance panel's rows and selection, kept while the app runs.
    #[serde(skip)]
    pub(crate) appearance_panel: crate::panels::appearance::AppearancePanel,
    /// The Stroke panel's state, kept while the app runs.
    #[serde(skip)]
    pub(crate) stroke_panel: crate::panels::stroke::StrokePanel,
    /// The Transparency panel's state, kept while the app runs.
    #[serde(skip)]
    pub(crate) transparency_panel: crate::panels::transparency::TransparencyPanel,
    /// The Graphic Styles panel's state, kept while the app runs.
    #[serde(skip)]
    // PLAN: assumed `crate::panels::graphic_styles::GraphicStylesPanel` (ap.AS17 names no type; appearance-w10).
    pub(crate) graphic_styles_panel: crate::panels::graphic_styles::GraphicStylesPanel,
    /// The symbols the Symbols panel has picked (Select All Unused, a click), by name, with the uid
    /// of the document they were picked in.
    #[serde(skip)]
    pub symbol_picks: (u64, Vec<String>),
    /// The Brushes panel's multi-selection and the click it belongs to: another document, other
    /// objects or another current brush ends it.
    #[serde(skip)]
    pub brush_selection: Option<(crate::panels::brushes::ClickKey, Selection<String>)>,
    /// The Brushes panel's view choices, kept while the app runs.
    #[serde(skip)]
    pub(crate) brushes_view: crate::panels::brushes::BrushesView,
    /// The Brush Options dialog that is open, while it is.
    #[serde(skip)]
    pub brush_options: Option<DialogId>,
    /// The selection of each open library panel, by panel id: its items and folders. Not saved.
    #[serde(skip)]
    pub(crate) library_selection: HashMap<String, Selection<crate::panels::library_panel::LibraryKey>>,
    /// The Libraries panel lists its items (on) instead of showing icons (off).
    #[serde(skip)]
    pub libraries_list_view: bool,
    /// The size of the Libraries panel's icons, picked in its panel menu (`ui.libraries.thumbnails`).
    #[serde(default)]
    pub libraries_thumbnails: crate::panels::libraries::ThumbnailSize,
    /// The Libraries panel's groups that are closed, as (library id, group name).
    #[serde(skip)]
    pub library_groups_closed: HashSet<(String, String)>,
    /// The library whose items are selected in the Libraries panel, and the selected ones. Not saved.
    #[serde(skip)]
    pub(crate) library_picks: (String, Selection<crate::panels::libraries::ItemKey>),
    /// The Libraries panel's search text.
    #[serde(skip)]
    pub library_search: String,
    /// The Separations Preview panel is still to scroll its Color Settings section into view:
    /// Edit › Color Settings… and Assign Profile… show the panel for it, and the section sits below
    /// the plates and Proof Setup, out of sight in a short window (#6419).
    #[serde(skip)]
    pub color_settings_scroll: bool,
    /// Type › Find Font…'s last Find In choice (`find_font::FIND_IN`), kept while the app runs.
    #[serde(skip)]
    pub find_font_in: String,
    #[serde(skip)]
    pub(crate) font_studio: Option<crate::font_studio::Studio>,
    /// The tab the Create Font window shows, kept while the app runs.
    #[serde(skip)]
    pub(crate) font_studio_view: crate::font_studio::View,
    #[serde(skip)]
    pub(crate) font_drafts: std::collections::BTreeMap<u64, crate::font_studio::Studio>,
    /// Import creates a drawing, so picker errors belong to the window instead of a drawing draft.
    #[serde(skip)]
    pub(crate) font_import_error: Option<String>,
    /// The name of the export that `font_import_error` comes from, in English; `None` for an import error.
    #[serde(skip)]
    pub(crate) font_import_error_export: Option<&'static str>,
    /// The fonts added to Import Fonts in the Create Font window, with the glyphs chosen, before a drawing is made.
    #[serde(skip)]
    pub(crate) font_import: Option<crate::font_studio::import_fonts::Import>,
    /// The latest outstanding Create Font open request; an older asynchronous answer is retired.
    #[serde(skip)]
    pub(crate) font_import_pick: Option<std::sync::Arc<()>>,
    #[serde(skip)]
    pub(crate) scroll_to_font_import_error: bool,
    /// How many PDF specimen exports the Create Font window has started, which numbers each one.
    #[serde(skip)]
    pub(crate) font_specimen_exports: u64,
    /// What each drawing's last saved font export left out, in English, by document UID; the
    /// Create Font panel translates each warning when it draws the active drawing's warnings.
    #[serde(skip)]
    pub(crate) font_export_warnings: std::collections::BTreeMap<u64, Vec<String>>,
    /// The status text a saved font export left for what it omitted, and [`Self::status_sets`] after it was
    /// shown. A later export that omits nothing clears the text if the status bar still shows it. Not saved.
    #[serde(skip)]
    pub(crate) font_export_status: Option<(String, u64)>,
    /// Ellipse Properties' Constrain Pie Angle link (Transform and Properties panels): a Pie Start
    /// or End Angle typed while it is on keeps each selected ellipse's pie span. Kept while the app
    /// runs; off at every launch.
    #[serde(skip)]
    pub constrain_pie_angle: bool,
    /// The Learn panel's tab, skill and tutorial, kept while the app runs.
    #[serde(skip)]
    pub learn: crate::panels::learn::View,
    #[serde(skip)]
    pub discover: crate::panels::discover::View,
    /// The Retype panel's list of matching fonts and its sample settings, kept while the app runs.
    #[serde(skip)]
    pub retype: crate::panels::retype::View,
    /// The tool whose place a Learn tutorial step's link shows (`learn.locateTool`), while its mark
    /// is on screen. Not saved.
    #[serde(skip)]
    pub learn_locate: Option<crate::panels::learn::locate::Locate>,
    /// The tutorials whose practice samples were opened, kept while the app runs.
    #[serde(skip)]
    pub learn_practice: crate::panels::learn::Practice,
    /// The Learn panel's tutorials finished and steps marked done, saved with the preferences.
    pub learn_progress: crate::panels::learn::progress::Progress,
    /// macOS: the bars, panels and documents are in one window ([`crate::application_frame`]).
    pub application_frame: bool,
    /// macOS: the app bar shows while the Application Frame is off.
    pub application_bar: bool,
    pub control_bar: bool,
    /// The Control bar is docked to the bottom of the window instead of the top
    /// (`window.control.dock`).
    pub control_bar_bottom: bool,
    /// The Control bar floats over the window at `control_bar_float_pos` instead of docking to an
    /// edge (`window.control.dock {edge: "float"}`); `control_bar_bottom` keeps the edge it last
    /// docked to.
    #[serde(default)]
    pub control_bar_floating: bool,
    /// The top-left corner of the floating Control bar in window points, kept while the bar is
    /// docked; none: the bar's first floating place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_bar_float_pos: Option<[f32; 2]>,
    /// The groups of the Control bar's options (`chrome::CONTROL_BAR_GROUPS`) that its panel menu
    /// has off (`window.control.options`); none: every group shows.
    #[serde(deserialize_with = "crate::chrome::read_hidden_groups")]
    pub control_bar_hidden_groups: BTreeSet<String>,
    /// Smaller cells and panel width for the main Tools panel, independent of its column count.
    #[serde(default)]
    pub toolbar_compact: bool,
    /// Advanced toolbar (every tool group) instead of the categorized Basic toolbar.
    #[serde(default)]
    pub toolbar_advanced: bool,
    #[serde(default = "yes")]
    pub task_bar: bool,
    /// Where the Contextual Task Bar was dragged or pinned, and the document it was moved in. Not
    /// saved: the bar starts under the selection at every launch.
    #[serde(skip)]
    pub task_bar_place: crate::canvas::bar_place::KeyedPlace,
    /// The Contextual Task Bar's actions (`canvas::TASK_BAR_ACTIONS`) that More Options › Bar
    /// Actions has off (`window.taskBar.actions`); none: the bar shows every action it offers.
    #[serde(deserialize_with = "crate::canvas::read_hidden_task_bar_actions")]
    pub task_bar_hidden_actions: BTreeSet<String>,
    /// Window › Quick Pen Toolbar: the Quick Pen tool shows its toolbar on the canvas. Hide Toolbar
    /// turns it off until the tool is selected again. Not saved.
    #[serde(skip, default = "yes")]
    pub quick_pen_bar: bool,
    /// Where the Quick Pen toolbar was dragged or pinned, and the document and kind of place it
    /// was moved in. Not saved: the toolbar starts beside the drawing at every launch.
    #[serde(skip)]
    pub quick_pen_bar_place: crate::canvas::bar_place::KeyedPlace,
    /// The Pathfinder panel's Shape Mode buttons make a compound shape on a click, and give the
    /// permanent Pathfinder result on Alt-click (off, the default: the other way round).
    #[serde(default)]
    pub shape_modes_compound: bool,
    /// The locked objects under the pointer at the last right-click on the canvas, with the
    /// document's `uid`: the context menu's Unlock submenu lists them while the menu is open. Not
    /// saved.
    #[serde(skip)]
    pub context_locked: Option<(u64, Vec<vectorcraft_doc::NodeId>)>,
    /// What the last right-click on the canvas with the Intertwine tool arranges, with the
    /// document's `uid`: the Intertwine group, the place and the object nearest to the pointer where
    /// three or more objects overlap ([`vectorcraft_tools::intertwine::menu_target`]). The context menu
    /// lists Bring to Front, Bring Forward, Send Backward and Send to Back for that object while it
    /// is open. Not saved.
    #[serde(skip)]
    pub context_intertwine: Option<(u64, vectorcraft_tools::intertwine::MenuTarget)>,
    /// What the last right-click on the canvas with the Artboard tool measured, for the context menu
    /// while it is open ([`crate::panels::artboards::MenuFacts`]). Not saved.
    #[serde(skip)]
    pub context_artboards: Option<crate::panels::artboards::MenuFacts>,
    /// The word with Auto Spell Check's red line under the last right-click on the canvas, for the
    /// context menu's suggestions, Ignore All and Add to Dictionary while it is open. Not saved.
    #[serde(skip)]
    pub context_spelling: Option<ContextSpelling>,
    /// Which link statuses the active document's images and placed documents have, for Select ›
    /// Linked, Embedded, Missing and Modified to be on only when some do (refreshed by
    /// [`crate::addons::select::link_status::refresh`]). Not saved.
    #[serde(skip)]
    pub link_statuses: crate::addons::select::link_status::Present,
    /// The Basic and Advanced toolbars as Edit Toolbar left them (none: as they ship).
    #[serde(default = "missing_toolbar_edits")]
    pub toolbar_edits: ToolbarEdits,
    /// The controls under the toolbar's tools that the All Tools drawer's Show section shows
    /// (`toolbar.show`).
    #[serde(default)]
    pub toolbar_show: ToolbarShow,
    /// Edit Toolbar's All Tools drawer is open beside the toolbar (`window.editToolbar`).
    #[serde(skip)]
    pub tools_drawer: bool,
    /// The toolbars made with New Toolbar, in the order they were made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_toolbars: Vec<CustomToolbar>,
    /// The Properties panel's Quick Actions as the user arranged them, by kind of selection
    /// ([`crate::panels::properties::quick_actions`]): a kind that is not listed shows the default ones.
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty",
        deserialize_with = "crate::panels::properties::quick_actions::deserialize"
    )]
    pub quick_actions: std::collections::BTreeMap<String, Vec<String>>,
    /// The toolbar made with New Toolbar that the open All Tools drawer edits (none: the Tools
    /// panel's toolbar).
    #[serde(skip)]
    pub drawer_toolbar: Option<String>,
    /// Tabs closed together by panel shortcuts, kept with their workspace return locations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub docking_hidden_groups: Vec<Vec<String>>,
    pub status_bar: bool,
    /// What the status bar's info field shows (its Show menu, `view.statusBarShow`): Current Tool by
    /// default and in state saved without it ([`crate::chrome::deserialize_status_bar_show`]).
    #[serde(default, deserialize_with = "crate::chrome::deserialize_status_bar_show")]
    pub status_bar_show: crate::chrome::StatusBarShow,
    pub help_bar: bool,
    /// Whether the Document Bar shows, once Window › Document Bar set it in the current workspace (none: on in Touch
    /// and off elsewhere, [`crate::workspaces::document_bar_on`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_bar: Option<bool>,
    pub view: ViewFlags,
    #[serde(skip)]
    pub brush_key_color_pick: Option<BrushKeyColorPick>,
    /// Rearrange for selected artboards waiting for its click on the canvas
    /// (`dialogs::rearrange_artboards`).
    #[serde(skip)]
    pub rearrange_placement: Option<RearrangePlacement>,
    /// A control request is being answered: its caller gets what fails as its reply, so no
    /// dialog says it too (`io::report_write_error`).
    #[serde(skip)]
    pub answering_control: bool,
    /// Last tool shown for each toolbar group (flyout selection sticks).
    pub group_tool: Vec<String>,
    /// The drawing tool last chosen in this window, which a two-finger tap in the Touch workspace
    /// returns to from the Selection tool ([`crate::touch::toggle_mode`]). Not saved.
    #[serde(skip)]
    pub touch_drawing_tool: Option<String>,
    pub status: String,
    /// The edit state in which the last start of a waiting palette event's run failed
    /// ([`crate::script_palettes::start_next`]). The event then waits for the person's next input,
    /// or for that state to change, before it starts again, and asks for no frame meanwhile. Not
    /// saved.
    #[serde(skip)]
    pub palette_start_failed: Option<u64>,
    /// How many times [`crate::VectorcraftApp::status`] has set `status`, so that work finishing
    /// later can tell whether the line it started with is still the latest one. Not saved.
    #[serde(skip)]
    pub status_sets: u64,
    /// `status` and `status_sets` in the last frame with no work in progress, or `None` once a command failed since.
    /// While work runs, the status bar shows only a message set since that frame. Not saved.
    #[serde(skip)]
    pub status_before_work: Option<(String, u64)>,
    /// How many batches of a script's print jobs the desktop's worker has failed to send, so that a
    /// batch sent later can tell a failure from before it was submitted from one since. Not saved.
    #[serde(skip)]
    pub script_print_failures: u64,
    /// The status bar's hover-note indexes for those failures, each with its count in
    /// `script_print_failures`, while those notes are kept. Not saved.
    #[serde(skip)]
    pub script_print_failure_notes: Vec<(u64, usize)>,
    /// The sent batch's note that heads the status bar's hover notes, so the next sent batch
    /// replaces it instead of adding another. Not saved.
    #[serde(skip)]
    pub script_print_receipt: Option<String>,
    /// The Replace Font request behind the status bar's warning ([`ReplaceFontWarning`]). Not saved.
    #[serde(skip)]
    pub replace_font_warning: Option<ReplaceFontWarning>,
    /// The last Use Profile Defaults warning or error and its [`Self::status_sets`] value. A successful retry clears
    /// the message if the status bar still shows it.
    /// Not saved.
    #[serde(skip)]
    pub profile_defaults_warning: Option<(String, u64)>,
    /// The message the last paste's warnings left and its [`Self::status_sets`] value. The next paste clears the
    /// message if the status bar still shows it. Not saved.
    #[serde(skip)]
    pub paste_warning: Option<(String, u64)>,
    /// The status text a save left when it omitted an SVG Source draft, and [`Self::status_sets`] after it was shown.
    /// Not saved.
    #[serde(skip)]
    pub(crate) svg_source_save_warning: Option<(String, u64)>,
    /// The warning a live control's last preview put in the status bar ([`crate::panels::live_run`]):
    /// the command previewed, [`Self::status_sets`] after the warning was shown, and its text. A later
    /// preview of the same command without a warning clears it while the status line still holds it.
    /// Not saved.
    #[serde(skip)]
    pub live_warning: Option<(String, u64, String)>,
    /// The last Find and Replace search ([`crate::dialogs::find_replace`]): the dialog's Find and
    /// Replace With text, its options and the place the search reached (the walk, `found`), which
    /// Edit › Find Next goes on from while the dialog is closed. Not saved.
    #[serde(skip)]
    pub last_find: Option<serde_json::Value>,
    /// The open Find and Replace dialog's `action` field, the button `ui.dialog.confirm` presses
    /// ([`crate::dialogs::find_replace::dialog_method`]); `None` is `find`. Not saved.
    #[serde(skip)]
    pub find_action: Option<String>,
    /// The notes of the last open that gave any, or of the last save or export, with the status
    /// text that names the first of them: hovering that text lists them when there are several.
    /// Not saved.
    #[serde(skip)]
    pub status_notes: Option<(String, Vec<String>)>,
    /// The status text and its individual command warnings, kept for localization at draw time.
    #[serde(skip)]
    pub(crate) status_command_warnings: Option<(String, Vec<String>)>,
    /// The start's notices, drawn before the messages of the files it opens and the scripts it runs
    /// ([`crate::start_notices`]). Not saved.
    #[serde(skip)]
    pub(crate) start_notices: Option<crate::start_notices::Kept>,
    /// A print receipt's status text and its parts (the receipt, then the warnings it shows), kept
    /// for localization at draw time.
    #[serde(skip)]
    pub(crate) status_print_parts: Option<(String, Vec<String>)>,
    /// An export status and the error from trying to open its location, translated separately.
    #[serde(skip)]
    pub status_reveal_error: Option<(String, String)>,
    /// The status text of a failed font install or font command and its error with the detail on a line of its own, kept
    /// for localization at draw time.
    #[serde(skip)]
    pub(crate) status_font_error: Option<(String, String)>,
    /// What the startup scripts' round under way left out ([`crate::script_runs`]): the runs that
    /// could not start and the notes on the Startup Scripts folder, shown again when its last run
    /// ends. Not saved.
    #[serde(skip)]
    pub startup_notes: Vec<String>,
    /// Literal startup-script names and authored errors, by position in `startup_notes`.
    #[serde(skip)]
    pub(crate) startup_note_text: Vec<Option<crate::script_runs::StartupNoteText>>,
    /// Startup text for the notes currently shown by the status bar.
    #[serde(skip)]
    pub(crate) status_startup_note_text: Vec<Option<crate::script_runs::StartupNoteText>>,
    /// Literal text with the app's words before and after it. While the status is these three
    /// together, translate only the app's words. Used for plug-in notices and script names. Not saved.
    #[serde(skip)]
    pub status_kept: Option<(String, String, String)>,
    /// The status and structured plug-in event failure translated when shown. Not saved.
    #[serde(skip)]
    pub status_plugin_event: Option<(String, vectorcraft_engine::plugin_events::Notice)>,
    pub palette_open: bool,
    pub palette_query: String,
    /// Set when the palette's shortcut, its command or the search icon opens or closes the palette,
    /// so that the palette starts at its first row the next time it is drawn, even when it closed
    /// and opened again before then. Not saved.
    #[serde(skip)]
    pub palette_toggled: bool,
    /// Screen mode: 0 normal, 1 full screen with menu, 2 full screen, 3 presentation
    /// ([`Self::screen_mode`] maps it to the shell's mode). Not saved: the app always starts in
    /// Normal Screen Mode, with its menus and panels (#472: a saved Presentation Mode came back on
    /// restart with no way out).
    #[serde(skip)]
    pub screen_mode: u8,
    /// The first of the two Escapes in a row that reset a rotated view while a tool other than Rotate View is
    /// selected ([`crate::shortcuts::escape`]). Not saved.
    #[serde(skip)]
    pub(crate) rotation_escape: Option<crate::shortcuts::RotationEscape>,
    /// Window › Arrange › Tile: the open documents share the document area, one pane each, until
    /// Consolidate All Windows. Not saved: the reference app does not save windows with a document.
    #[serde(skip)]
    pub tiled: bool,
    /// How Tile lays the panes out: in a grid, side by side, stacked, or 2-up to 6-up. Not saved,
    /// as `tiled` is not.
    #[serde(skip)]
    pub tile_layout: crate::canvas::TileLayout,
    /// Window › Arrange › Float in Window, Float All in Windows and Cascade: the documents in
    /// floating windows of their own, out of the tab strip, until Consolidate All Windows. Not
    /// saved, as `tiled` is not.
    #[serde(skip)]
    pub floating: Vec<crate::doc_windows::DocWindow>,
    /// The window (its document's uid and its view's number) the tab strip shows while the current
    /// window is a floating one: the tabbed window that was current last.
    #[serde(skip)]
    pub tab_document: Option<(u64, u32)>,
    /// Draw Normal / Behind / Inside.
    pub draw_mode: u8,
    /// The Home screen's recent files as cards or a list.
    #[serde(deserialize_with = "deserialize_home_view")]
    pub home_view: RecentView,
    /// Recorded actions (Actions panel), persisted with the UI preferences under their old key.
    #[serde(rename = "action_sets", default = "crate::panels::actions::default_list", with = "crate::panels::actions::prefs")]
    pub actions: craft::automation::actions::ActionList,
    /// The current set of the Actions panel by name (its name clicked, one of its actions clicked,
    /// or made with New Set): a recording goes into it and Set Options renames it. An index saved
    /// by older versions is turned into the name when the file is read
    /// ([`crate::settings::parse_legacy`]).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::panels::actions::deserialize_current_set")]
    pub action_set: Option<String>,
    /// The Actions panel's view: its selection, open rows and Button Mode. Button Mode is kept
    /// with the UI preferences under its old key; the rest lasts the session.
    #[serde(rename = "action_button_mode", default, with = "crate::panels::actions::prefs::button_mode")]
    pub actions_panel: craft::automation::ui::actions::ActionsPanelState,
    /// Inclusion flags saved while an Alt sweep is held in the Actions panel.
    #[serde(skip)]
    pub(crate) action_include_preview: Option<crate::panels::actions::IncludePreview>,
    /// The marks from before the press that is held on the Actions panel's include or dialog cells.
    #[serde(skip)]
    pub(crate) action_flipped: Option<crate::panels::actions::FlippedMarks>,
    /// Which steps of the actions have a dialog, for the list as it was last read.
    #[serde(skip)]
    pub(crate) action_dialog_steps: Option<crate::panels::actions::DialogStepsCache>,
    /// The Script Console's selected entries. Not saved.
    #[serde(skip)]
    pub script_console_selection: Selection<u64>,
    /// Recording in progress: (set index, action name, journal length when recording started).
    #[serde(skip)]
    pub recording: Option<(usize, String, usize)>,
    /// The identity assigned to the most recently started recording.
    #[serde(skip)]
    pub recording_id: u64,
    /// The steps the app journaled for files that it wrote itself
    /// ([`vectorcraft_engine::Session::journal_written`]).
    #[serde(skip)]
    pub(crate) written_steps: crate::panels::actions::WrittenSteps,
    /// The name of the action the recording in progress records into, the one New Action made or
    /// the one selected when Begin Recording started it: Stop gives it the recorded steps. None
    /// when Stop adds a new action, as after Begin Recording with no action selected.
    #[serde(skip)]
    pub recording_into: Option<String>,
    /// Where in the action [`UiState::recording_into`] names Stop puts the recorded steps: before
    /// the step at this index, or None after its last step.
    #[serde(skip)]
    pub recording_at: Option<usize>,
    /// The length of the action set file that Stop Playing/Recording would leave without the steps
    /// recorded so far, once measured; None until then, and again after an app command, which may
    /// change the sets.
    #[serde(skip)]
    pub recording_base: Option<usize>,
    /// The steps recorded so far and the bytes they add to that file, at most, as last counted: (the
    /// journal's rewrites, the recording's first entry, the journal's length, the steps, the bytes)
    /// ([`vectorcraft_engine::Journal::rewrites`]).
    #[serde(skip)]
    pub recording_tail: Option<(u64, usize, usize, usize, usize)>,
    /// The journal as the recording in progress last checked it against the limits of an action
    /// set file: (its rewrites, its length) ([`crate::panels::actions::after_journaled_edit`]).
    #[serde(skip)]
    pub recording_checked: Option<(u64, usize)>,
    /// How actions play (Actions panel menu › Playback Options…), kept with the UI preferences.
    #[serde(default, deserialize_with = "crate::panels::actions::deserialize_playback")]
    pub action_playback: crate::panels::actions::PlaybackOptions,
    /// The playback at Step by Step or Pause For in progress, if any. Not saved.
    #[serde(skip)]
    pub action_playing: Option<crate::panels::actions::Playing>,
    /// The keyboard shortcut sets and which one is active (Edit › Keyboard Shortcuts).
    #[serde(default, with = "crate::keymap::stored::profiles")]
    pub shortcut_sets: craft::keymap::Profiles,
    /// The shortcut keys of files from before [`Self::shortcut_sets`]: read once into it
    /// ([`Self::sanitized`]), never written.
    #[serde(flatten)]
    pub legacy_shortcuts: LegacyShortcuts,
    /// Workspace before Preferences › Devices › Enable Touch Workspace switched to Touch (#394).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_workspace_restore: Option<String>,
    /// File → Open Recent Files, most recent first.
    #[serde(default)]
    pub recent_files: Vec<String>,
    /// UTF-8 paths resolved on disk when entries in [`Self::recent_files`] were noted.
    /// File → Open Recent Files uses matching cached paths to find entries to resolve again.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub recent_keys: HashMap<String, String>,
    /// Entries of [`Self::recent_files`] looked up on disk this session, found or not, so an entry
    /// with no path in [`Self::recent_keys`] is looked up at most once a session.
    #[serde(skip)]
    pub(crate) recent_looked_up: HashSet<String>,
    /// Entries of [`Self::recent_files`] with a background lookup that has not ended: the automation
    /// roots each lookup was started under. Noting an entry again drops its lookups from here.
    #[serde(skip)]
    pub(crate) recent_pending: HashMap<String, Vec<std::sync::Arc<vectorcraft_engine::file_access::ScopeHandle>>>,
    /// The folder each kind of file pick chose last, by the pick's purpose: the next pick of that
    /// kind starts there (the desktop host's file service).
    #[serde(default)]
    pub last_folders: HashMap<String, std::path::PathBuf>,
    /// Type → Recent Fonts, most recent first.
    #[serde(default)]
    pub recent_fonts: Vec<String>,
    /// Help › Search Commands' Recent Commands list: the last picks, most recent first.
    #[serde(default, deserialize_with = "deserialize_recent_commands")]
    pub recent_commands: Vec<craft::keymap::CommandRef>,
    /// How many times each command was picked in Help › Search Commands, which ranks the commands
    /// picked most often first among results that match as well.
    #[serde(default, deserialize_with = "crate::palette::deserialize_command_uses")]
    pub command_uses: crate::palette::CommandUses,
    /// Families starred in the font menus (the ★ filter shows only these).
    #[serde(default)]
    pub favorite_fonts: Vec<String>,
    /// Sample text choice for the standalone font family dropdowns.
    #[serde(default)]
    pub font_sample_text: Option<String>,
    /// Engine preferences (Edit → Preferences), persisted alongside the UI state.
    #[serde(default)]
    pub engine_prefs: Value,
    /// Native-picker-only raster editor; never exposed as an engine preference or dialog field.
    #[serde(default)]
    pub original_editor: crate::OriginalEditorChoice,
    /// Color Guide panel: variation kind, steps and amount (Color Guide Options).
    #[serde(default)]
    pub color_guide: vectorcraft_color::harmony::GuideOptions,
    /// The library panels' settings (Window → Swatch Libraries, Graphic Style Libraries): of each
    /// library opened, and of the persistent ones, which reopen at startup, also once closed
    /// ([`crate::panels::library_panel`], `ui.libraryPanel`).
    #[serde(default)]
    pub library_panels: Vec<crate::panels::library_panel::LibraryPanel>,
    /// What each open plug-in panel shows, by plug-in id: its plug-in's last answer and its fields'
    /// values ([`crate::panels::plugin_panel`]). Not saved: a panel asks its plug-in again.
    #[serde(skip)]
    pub plugin_panels: std::collections::BTreeMap<String, crate::panels::plugin_panel::PluginPanel>,
    /// Named parameters saved by the user in VectorCraft's hosted plug-in dialogs.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub plugin_presets: crate::dialogs::plugin::SavedPresets,
    /// Flattener Preview panel: highlight, overprints, preset and options (`ui.flattenerPreview`).
    #[serde(default)]
    pub flattener_preview: crate::panels::flattener_preview::Settings,
    /// Fold Preview window: fold amount, view, zoom, perspective, inside color, fold lines and
    /// base panel (`ui.foldPreview`).
    #[serde(default)]
    pub fold_preview: crate::addons::packaging::preview::Settings,
    /// Color Guide panel: Limit to Library, a swatch library id, "document" (the document's
    /// swatches) or "" (none) (`ui.colorGuideLimit`).
    #[serde(default)]
    pub color_guide_limit: String,
    /// Color Guide panel: Show None, Black and White in its panel menu, which draws the three
    /// swatches beside the harmony rule (`colorGuide.plain_colors`).
    #[serde(default = "yes", deserialize_with = "crate::panels::color::deserialize_show_recent_colors")]
    pub color_guide_plain_colors: bool,
    /// Color Guide panel: the base color, set by a color chosen in the Color panel, the Swatches
    /// panel or the Color Picker and by the panel's base chip (none: the current color). Not
    /// saved.
    #[serde(skip)]
    pub color_guide_base: Option<vectorcraft_color::Color>,
    /// Color Guide panel: the spot color swatch the base is a tint of, when it was chosen from one
    /// ([`crate::panels::color_guide::SpotBase`]). Not saved.
    #[serde(skip)]
    pub color_guide_spot: Option<crate::panels::color_guide::SpotBase>,
    /// Align panel: the Align To choice, Selection or Artboard, which Object → Align and the align
    /// buttons follow ([`crate::panels::align::with_align_to`]).
    #[serde(default, deserialize_with = "crate::panels::align::deserialize_align_to")]
    pub align_to: crate::panels::align::AlignTo,
    /// Align panel: the Distribute Spacing value in points, which the Distribute Objects and
    /// Distribute Spacing buttons and their commands send while there is a key object or a key
    /// guide ([`crate::panels::align::run_button`]). Not saved.
    #[serde(skip)]
    pub align_spacing: f64,
    /// Color panel: its layout, ramp, Hide Options, Show Recent Colors and RGB in percent
    /// (`ui.colorPanel`); a value that does not read gives the defaults
    /// ([`crate::panels::color::deserialize_panel_state`]).
    #[serde(default, deserialize_with = "crate::panels::color::deserialize_panel_state")]
    pub color_panel: craft::color_ui::ui::ColorPanelState,
    /// Hide Options and Show Recent Colors of the Color panel in pop-ups: the Fill and Stroke chips' Color Mixer and
    /// the gradient stop's, which has no Recent Colors row (`ui.colorPanel {popup: true}`). A missing or unreadable value shows both
    /// ([`crate::panels::color::deserialize_popup_view`]).
    #[serde(default, deserialize_with = "crate::panels::color::deserialize_popup_view")]
    pub color_popup: crate::panels::color::PopupView,
    /// The color the Color panel's mode was picked for, which shows in that mode ([`crate::panels::color::ModeView`]).
    /// Not saved.
    #[serde(skip)]
    pub(crate) color_mode_view: Option<crate::panels::color::ModeView>,
    /// The Color Wheel panel's session state. Not saved.
    #[serde(skip)]
    pub color_wheel_panel: crate::panels::color_wheel::WheelUi,
    /// The Color Themes panel's session state. Not saved.
    #[serde(skip)]
    pub color_themes_panel: crate::panels::color_themes::ThemesUi,
    /// The Color Guide panel's session state. Not saved.
    #[serde(skip)]
    pub color_guide_panel: crate::panels::color_guide::Model,
    /// The Gradient panel's session state. Not saved.
    #[serde(skip)]
    pub gradient_panel: crate::panels::gradient::GradientUi,
    /// The Swatches panel's selection, kept swatch and focus. Not saved.
    #[serde(skip)]
    pub(crate) swatches_panel: crate::panels::swatches::Model,
    /// The open Swatch Options dialog's record. Not saved.
    #[serde(skip)]
    pub(crate) swatch_options: Option<crate::dialogs::swatch_options::Open>,
    /// The open New Swatch dialog's record. Not saved.
    #[serde(skip)]
    pub(crate) new_swatch: Option<crate::dialogs::new_swatch::Open>,
    /// Color Wheel panel: the wheel or the box, the box's channel, the slider rows, the
    /// out-of-gamut shading, Show Opacity, Show Hex Field, Show Contrast, Contrast For and Contrast
    /// Background, and the color vision row (`ui.colorWheel`,
    /// [`crate::panels::color_wheel::deserialize_settings`]).
    #[serde(default, deserialize_with = "crate::panels::color_wheel::deserialize_settings")]
    pub color_wheel: crate::panels::color_wheel::Settings,
    /// Swatches panel: Show Recent Colors in its panel menu, which draws the panel's Recent Colors
    /// row (#6617). Separate from the Color panel's.
    #[serde(default = "yes", deserialize_with = "crate::panels::color::deserialize_show_recent_colors")]
    pub swatches_show_recent_colors: bool,
    /// Show Recent Colors of the Swatches panel in a Fill/Stroke chip pop-up, whose menu sets it.
    #[serde(default = "yes", deserialize_with = "crate::panels::color::deserialize_show_recent_colors")]
    pub swatches_popup_show_recent_colors: bool,
    /// The SVG Options chosen last (`svg` object of the export/save commands; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub svg_options: Value,
    /// Direct confirmations invalidate pending Export As SVG defaults.
    #[serde(skip)]
    pub(crate) svg_options_generation: u64,
    /// Recency of successful Export As SVG writes, independent of the overall export format.
    #[serde(skip)]
    pub(crate) svg_options_written: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) export_as_last: Option<crate::dialogs::export_as::LastExport>,
    /// File → Place: Link is on (the Place dialog remembers it).
    #[serde(default = "yes")]
    pub place_link: bool,
    /// File → Place: Show Import Options is on (the Place dialog remembers it). Each placed file
    /// with import options (a PDF's page and box, a DXF drawing, a text file) asks for them first;
    /// off, it is placed with the options last confirmed for its format.
    #[serde(default = "yes")]
    pub place_import_options: bool,
    /// The Text Import Options confirmed last (`file.place`'s `text` options; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub text_import: Value,
    /// The documents (uids) whose Missing Fonts dialog waits until no dialog is open, the next one to
    /// show first.
    #[serde(skip)]
    pub pending_fonts: Vec<u64>,
    /// The graphics context whose Missing Fonts question has not been settled.
    #[serde(skip)]
    pub(crate) pending_font_answer: Option<u64>,
    /// The plug-ins the last launch was loading when it stopped (`{item, items}`, each
    /// `{id, file, name, label}`, `item` the first of `items`), while the user has not chosen what
    /// to do about them.
    #[serde(skip)]
    pub stopped_plugin: Option<Value>,
    /// The open Proof Setup dialog's record: the proof view it found and the one its preview
    /// shows on the canvas.
    #[serde(skip)]
    pub(crate) proof_setup: Option<crate::dialogs::proof_setup::Open>,
    /// The search the Missing Fonts dialog started (`text.findFontFiles`'s `id`), stopped once the
    /// dialog is gone.
    #[serde(skip)]
    pub dialog_search: Option<u64>,
    /// The search the Find Linked Files dialog started (`links.findFiles`'s `id`), stopped once the
    /// dialog is gone.
    #[serde(skip)]
    pub links_search: Option<u64>,
    /// The DXF Options chosen last (`document.exportDxf` options; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub dxf_options: Value,
    /// The EPS Options chosen last (`document.exportEps` options; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub eps_options: Value,
    /// The HP-GL Options chosen last (`document.export` HP-GL options; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub hpgl_options: Value,
    /// The Cut dialog's settings from its last Export Cut File or Dry Run (null: never used):
    /// `machine`, the layout fields, and `presets`, each machine's tool settings by machine id.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub cut: Value,
    /// The Recolor Artwork Preserve checkboxes confirmed last (`preserveWhite`, `preserveBlack`,
    /// `preserveGrays`; null: never used): its dialog opens with them (#2960).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub recolor_preserve: Value,
    /// The spacing used the last time Rearrange All Artboards was confirmed.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub rearrange_artboards_spacing: Value,
    /// The DXF Import Options chosen last (fit, scaleLineweights, center, mergeLayers; null:
    /// never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub dxf_import: Value,
    /// The PSD Import Options chosen last (layers, hiddenLayers, importSlices; null: never used).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub psd_import: Value,
    /// The Home screen is shown over the open documents (`app.home`): the active document's uid
    /// and the document count when it opened. Choosing a tab, or a document opening, closing or
    /// becoming active, leaves it.
    #[serde(skip)]
    pub home: Option<(Option<u64>, usize)>,
    /// The document the Home screen covered when it was shown ([`crate::menus::covered_document`]): a frame that finds
    /// it changed closes the Home screen ([`crate::menus::reveal_changed`]). Dropped once the Home screen closes.
    #[serde(skip)]
    pub(crate) home_document: Option<(u64, std::sync::Arc<vectorcraft_doc::Document>)>,
    /// The Image Trace objects the canvas draws with the Source Image view while the Image Trace
    /// panel's eye button is held down ([`vectorcraft_render::RenderOptions::trace_source`]).
    #[serde(skip)]
    pub trace_hold_source: Option<std::sync::Arc<Vec<vectorcraft_doc::NodeId>>>,
    /// The window whose pointer holds the eye button down: the main window, or the floating
    /// window of the Image Trace panel. The canvas ends the hold when that window's primary button is up.
    #[serde(skip)]
    pub trace_hold_viewport: egui::ViewportId,
    /// Ignore Color's one-shot canvas sampler; independent of the eye button's press lifetime.
    #[serde(skip)]
    pub trace_ignore_sampler: Option<TraceIgnoreSampler>,
    /// Layers panel › Panel Options… (row size, thumbnails, Show Layers Only, Locate Selected Objects).
    #[serde(default)]
    pub layers_panel: crate::panels::layers::PanelOptions,
    /// Navigator panel › Panel Options… (the view box color, Draw Dashed Lines as Solid Lines) and
    /// the panel menu's View Artboard Contents Only.
    #[serde(default)]
    pub navigator_panel: crate::panels::navigator::PanelOptions,
    /// Attributes panel › Panel Options… (how many recent URLs the URL menu lists).
    #[serde(default)]
    pub attributes_panel: crate::panels::attributes::PanelOptions,
    /// The Layers panel's session state: its Filter (`ui.layersFilter`), selection and open rows.
    /// It is not saved and lasts the session, as the Search All text does.
    #[serde(skip)]
    pub layers_ui: crate::panels::layers::LayersUi,
    /// The Artboards panel's session state. Not saved.
    #[serde(skip)]
    pub artboards_ui: crate::panels::artboards::ArtboardsUi,
    /// The History panel's Show Bookmarks Only and the bookmark it shows for editing. Not saved.
    #[serde(skip)]
    pub history_ui: crate::panels::history::HistoryUi,
    /// The Action Studio panel's selection and stepped playback. Not saved.
    #[serde(skip)]
    pub action_studio_ui: crate::panels::action_studio::ActionStudioUi,
    /// The Info panel's Hide Options. Not saved.
    #[serde(skip)]
    pub info_hide_options: bool,
    /// The Document Info panel's view. Not saved.
    #[serde(skip)]
    pub doc_info: crate::panels::doc_info::DocInfoView,
    /// The Links panel's options, selection and scroll. Not saved.
    #[serde(skip)]
    pub(crate) links: crate::panels::links::LinksModel,
    /// The Swatches, Graphic Styles and Symbols panels' views, chosen in their panel menus
    /// (`ui.panelView`). They are not saved and last the session.
    #[serde(skip)]
    pub swatches_view: crate::panels::swatches::View,
    #[serde(skip)]
    pub graphic_styles_view: crate::panels::graphic_styles::View,
    #[serde(skip)]
    pub symbols_view: crate::panels::symbols::View,
    /// The Image Trace panel's Advanced section is open (as it was last left).
    #[serde(default = "yes")]
    pub image_trace_advanced: bool,
    /// The Image Trace panel's Preview: a setting changed in the panel traces the selected Image
    /// Trace object again at once. Off, the changes wait in the panel until Trace applies them.
    #[serde(default = "yes")]
    pub image_trace_preview: bool,
    /// The Glyphs panel's category, zoom and recent glyphs.
    #[serde(default)]
    pub glyphs_panel: craft::font_manager::glyphs::GlyphsPanelSettings,
    /// The Fonts panel's sample text, preset and size, and whether its note about downloads was closed.
    #[serde(default)]
    pub fonts_panel: craft::font_manager::FontsPanelSettings,
    /// The family and style the Glyphs panel shows when it does not follow the selection. Not saved.
    #[serde(skip)]
    pub glyphs_font: Option<(String, String)>,
    /// The glyph the Glyphs panel marked last. Not saved.
    #[serde(skip)]
    pub glyphs_marked: Option<craft::font_manager::glyphs::GlyphCell>,
    /// The font menus' filters (class, favourites, similar, script). Not saved.
    #[serde(skip)]
    pub font_filters: craft::font_manager::picker::FontFilters,
    /// The Character panel's Hide Options. Not saved.
    #[serde(skip)]
    pub character_hide_options: bool,
    /// The Character panel's font height reference. Not saved.
    #[serde(skip)]
    pub character_font_height: bool,
    /// The Snap to Glyph options show in the Character panel. Not saved.
    #[serde(skip)]
    pub snap_to_glyph_options: bool,
    /// The Snap to Glyph options are still to scroll into view. Not saved.
    #[serde(skip)]
    pub snap_to_glyph_reveal: bool,
    /// The Paragraph panel's Hide Options. Not saved.
    #[serde(skip)]
    pub paragraph_hide_options: bool,
    /// The Tabs panel's session state. Not saved.
    #[serde(skip)]
    pub(crate) tabs_panel: crate::panels::tabs::TabsPanel,
    /// The Character and Paragraph Styles panels' session state. Not saved.
    #[serde(skip)]
    pub(crate) text_styles: crate::panels::text_styles::StylesPanels,
    /// The Properties panel's open sections. Not saved.
    #[serde(skip)]
    pub properties_panel: crate::panels::properties::PropertiesUi,
    /// The Transform panel's reference point and popover. Not saved.
    #[serde(skip)]
    pub transform_panel: crate::panels::transform::TransformUi,
    /// The Parametric Shape panel's W or H gesture in progress. Not saved.
    #[serde(skip)]
    pub(crate) parametric_shape_resize: Option<crate::addons::pathtools::shape::Resize>,
    /// State of the Advanced Find & Replace Art panel. Not saved.
    #[serde(skip)]
    pub find_replace_art_panel: crate::panels::find_replace_art::FindReplaceArtUi,
    /// State of the minimalist Advanced Search & Replace panel. Not saved.
    #[serde(skip)]
    pub search_replace_panel: crate::panels::search_replace::SearchReplaceUi,
    /// The panel color field that takes picked colors. Not saved.
    #[serde(skip)]
    pub(crate) color_fields: crate::color_fields::ColorFields,
    /// Last egui pass in which the Parallel Offset panel was rendered (for Live Preview). Not saved.
    #[serde(skip)]
    pub(crate) parallel_offset_shown_pass: Option<u64>,
    /// Live drag preview value (`0.0..=100.0`) for the isolation bar's `Dim others` slider, kept
    /// apart from `session.prefs` until the drag commits. Not saved.
    #[serde(skip)]
    pub(crate) isolation_dim_drag: Option<f64>,
    /// The isolation bar was drawn since [`crate::chrome::drop_unshown_dim`] last ran. Not saved.
    #[serde(skip)]
    pub(crate) isolation_dim_shown: bool,
    /// Cached Parallel Offset panel preview paths, recomputed only when doc/selection/options change.
    #[serde(skip)]
    pub(crate) parallel_offset_preview: Option<crate::addons::pathtools::parallel_offset::PreviewCache>,
    /// The length being typed in the Path Length panel. Not saved.
    #[serde(skip)]
    pub path_length_panel: crate::panels::path_length::PathLengthUi,
    /// The panel parts a panel menu's Hide Options turned off. Not saved.
    #[serde(skip)]
    pub hidden_parts: BTreeSet<&'static str>,
    /// The panels' settings in pop-ups, apart from the docked and floating panels'. Not saved.
    #[serde(skip)]
    pub(crate) popup_views: crate::panels::popup_view::PopupViews,
    /// The popovers open in the Control bar. Not saved.
    #[serde(skip)]
    pub(crate) bar_popovers: crate::chrome::BarPopovers,
    /// The open Fill/Stroke chip popover of the Control bar or the Properties panel. Not saved.
    #[serde(skip)]
    pub paint_popover: Option<crate::panels::PaintPopover>,
    /// The largest size the open Fill/Stroke chip popover's body has taken, and the Color Mixer view it was taken
    /// with. Not saved.
    #[serde(skip)]
    pub(crate) paint_popover_size: (crate::panels::color::PopupView, crate::panels::HeldSize),
    /// The Image Trace panel's shown settings and preset picker. Not saved.
    #[serde(skip)]
    pub(crate) image_trace_panel: crate::panels::image_trace::ImageTraceUi,
    /// The Asset Export panel's selection, applied preset and Save As name, per document. Not saved.
    #[serde(skip)]
    pub(crate) asset_export_panel: crate::panels::asset_export::AssetExportPanel,
    /// The Pattern Options panel's chosen pattern. Not saved.
    #[serde(skip)]
    pub(crate) pattern_options_panel: crate::panels::pattern_options::PatternOptionsPanel,
    /// The SVG Interactivity panel's chosen event. Not saved.
    #[serde(skip)]
    pub(crate) svg_interactivity_panel: crate::panels::svg_interactivity::SvgInteractivityPanel,
    #[serde(skip)]
    pub(crate) svg_source_editor: crate::panels::svg_source::Editor,
    /// The CSS Properties panel's options. Not saved.
    #[serde(skip)]
    pub(crate) css_properties_panel: crate::panels::css_properties::CssPropertiesPanel,
    /// The Production Preflight panel's options and recheck cache. Not saved.
    #[serde(skip)]
    pub(crate) preflight_panel: crate::panels::preflight::PreflightPanel,
    /// The press count of the last press that was no click (an Image Trace pick took it, or it dragged), which offsets
    /// the presses of its run. Not saved.
    #[serde(skip)]
    pub trace_pick_clicks: u32,
    /// This frame ended a stale Image Trace pick while the primary button went down: the pick takes that press. Not saved.
    #[serde(skip)]
    pub(crate) trace_pick_stale: bool,
    /// Where the canvas's context menu opened (screen points), while it is open. Not saved.
    #[serde(skip)]
    pub context_menu_at: Option<egui::Pos2>,
}

/// The panel fields older files saved before the shared dock: read through aliases (a workspace
/// record spells them in camelCase) and never written. [`crate::layout_migration::migrate_ui`]
/// turns them into [`UiState::dock_workspace`] and [`UiState::tools_last_used`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LegacyDock {
    /// The arrangement once the canvas joined the dock.
    #[serde(skip_serializing)]
    pub docking: Option<craft::behavior::dock::Layout<String>>,
    /// Closed panels and floating panels, with the place each goes back to.
    #[serde(skip_serializing, alias = "dockingHidden")]
    pub docking_hidden: std::collections::BTreeMap<String, craft::behavior::dock::Location<String>>,
    /// Panels dropped on the icon column.
    #[serde(skip_serializing, alias = "dockingIcons")]
    pub docking_icons: BTreeSet<String>,
    /// The panels shown by dock groups collapsed to their tabs.
    #[serde(skip_serializing, alias = "dockingCollapsed")]
    pub docking_collapsed: BTreeSet<String>,
    /// Floating panel groups from before the canvas joined the dock.
    #[serde(skip_serializing, alias = "floatingPanels")]
    pub floating_panels: Vec<FloatingPanels>,
    /// The tab in front in the dock's tabbed group.
    #[serde(skip_serializing, alias = "dockTab")]
    pub dock_tab: DockTab,
    /// Tab order in the dock's tabbed group when it differs from [`DockTab::ALL`].
    #[serde(skip_serializing, alias = "dockTabOrder")]
    pub dock_tab_order: Vec<DockTab>,
    /// The dock's tabbed group was collapsed to icons.
    #[serde(skip_serializing, alias = "dockCollapsed")]
    pub dock_collapsed: bool,
    /// The main dock column's width in screen points.
    #[serde(skip_serializing, alias = "dockWidth")]
    pub dock_width: Option<f32>,
    /// The Tools panel floated with its top-left corner here.
    #[serde(skip_serializing, alias = "toolbarPos")]
    pub toolbar_pos: Option<[f32; 2]>,
    /// The docked Tools panel stood on the right.
    #[serde(skip_serializing, alias = "toolbarRight")]
    pub toolbar_right: bool,
    /// The docked Tools panel stood between the left-side panels and the canvas.
    #[serde(skip_serializing, alias = "toolsBesideCanvas")]
    pub tools_beside_canvas: bool,
    /// The Tools panel showed two columns.
    #[serde(skip_serializing, alias = "toolbarDouble")]
    pub toolbar_double: bool,
    /// Tool flyouts torn off the toolbar into floating strips.
    #[serde(skip_serializing, alias = "floatingFlyouts")]
    pub floating_flyouts: Vec<FloatingFlyout>,
    /// The tool each toolbar slot showed last, keyed by the slot's first tool id.
    #[serde(skip_serializing, alias = "slotTool")]
    pub slot_tool: std::collections::BTreeMap<String, String>,
}

/// The shortcut keys older files saved: the overrides, the set's name and the hold shortcuts. Read
/// once into [`UiState::shortcut_sets`] and never written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LegacyShortcuts {
    /// Command id, `tool:<id>` or `panel:<id>` → chord text, as earlier versions wrote them.
    #[serde(rename = "shortcut_overrides", skip_serializing)]
    pub overrides: Value,
    /// The shortcut set's name.
    #[serde(rename = "shortcut_set", skip_serializing)]
    pub set: Option<String>,
    /// Hold shortcuts: command id, `tool:<id>` or `panel:<id>` → a character key.
    #[serde(rename = "shortcut_holds", skip_serializing)]
    pub holds: Value,
}

impl LegacyShortcuts {
    /// Whether the file had none of the old keys.
    fn is_empty(&self) -> bool {
        self.overrides.is_null() && self.set.is_none() && self.holds.is_null()
    }
}

/// Reads the Recent Commands list: a command with its parameters, or a command id as older
/// versions saved it. Search Commands itself is never listed.
fn deserialize_recent_commands<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<craft::keymap::CommandRef>, D::Error> {
    let values = Vec::<Value>::deserialize(d)?;
    Ok(values
        .into_iter()
        .filter_map(|value| match value {
            Value::String(id) => Some(crate::keymap::command_of(&id)),
            other => serde_json::from_value(other).ok(),
        })
        .filter(|command| command.id != "help.commandPalette")
        .collect())
}

/// A tool group's flyout torn off the toolbar: it floats as its own panel until its × puts it back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatingFlyout {
    /// The group's tools in flyout order; the first one names the toolbar slot.
    pub tools: Vec<String>,
    /// Top-left corner in screen points.
    pub pos: [f32; 2],
}

impl FloatingFlyout {
    /// Keep strips of known tools, one per group (a hand-edited preferences file).
    pub fn sanitize(strips: &mut Vec<FloatingFlyout>) {
        let mut seen = std::collections::BTreeSet::new();
        strips.retain_mut(|f| {
            f.tools.retain(|id| vectorcraft_tools::tool_info(id).is_some());
            f.tools.first().is_some_and(|k| seen.insert(k.clone()))
        });
    }
}

/// A toolbar made with Window › Toolbars › New Toolbar (`window.toolbar.new`), filled with tools
/// from the All Tools drawer and kept with the workspace it was made in. Where it shows is the
/// dock's: its panel is `toolbar:<id>` in [`UiState::dock_workspace`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomToolbar {
    /// Names its panel (`toolbar:<id>`); 0 in files saved before toolbars had ids, until the
    /// conversion gives it one.
    #[serde(default)]
    pub id: u32,
    /// The name it is listed under in Window › Toolbars.
    pub name: String,
    /// Its slots, each a tool group (the first tool is the slot's default).
    #[serde(default)]
    pub slots: Vec<Vec<String>>,
    /// The tool each slot showed last.
    #[serde(default)]
    pub last_used: craft::ui::rails::LastUsed<String>,
    /// Older files: it showed. Read by the conversion, never written.
    #[serde(default = "yes", skip_serializing)]
    pub shown: bool,
    /// Older files: its top-left corner while it floated. Read by the conversion, never written.
    #[serde(default, skip_serializing)]
    pub pos: [f32; 2],
    /// Older files: its place in the stack of toolbars docked along an edge. Read by the
    /// conversion, never written.
    #[serde(default, skip_serializing)]
    pub dock: Option<u32>,
    /// Older files: it docked along the right edge. Read by the conversion, never written.
    #[serde(default, skip_serializing)]
    pub dock_right: bool,
    /// Older files: the tool each slot showed, keyed by the slot's first tool. Read by the
    /// conversion, never written.
    #[serde(default, skip_serializing)]
    pub slot_tool: std::collections::BTreeMap<String, String>,
    /// Older files: its tools showed in two columns. Read by the conversion, never written.
    #[serde(default, skip_serializing)]
    pub double: bool,
    /// Older files: the groups torn off it. Read by the conversion, never written.
    #[serde(default, skip_serializing)]
    pub floating: Vec<FloatingFlyout>,
    /// Its command buttons, after its tools: Command Palette result ids (a command's id, or
    /// `plugin:`, `effect:` or `panel:` and an id) and ids of menu bar items
    /// (`custom_toolbars::items`). A command that is gone, such as an uninstalled plug-in's, is kept
    /// and shows as unavailable until it comes back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// The labels given to its command buttons with Rename Button…, keyed by the command's id. A
    /// button without one shows its command's label.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, String>,
}

/// A category of an edited toolbar: its name (one of the Basic toolbar's; none in the Advanced
/// toolbar) and its slots, each a tool group (the first tool is the slot's default).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolbarCategory {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub slots: Vec<Vec<String>>,
}

/// The controls under the toolbar's tools, each shown or hidden from the All Tools drawer's Show
/// section: Fill and Stroke (the proxy), Coloring (Color, Gradient, None), Draw Mode and Screen
/// Mode. All shown as it ships.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolbarShow {
    #[serde(default = "yes")]
    pub fill_stroke: bool,
    #[serde(default = "yes")]
    pub coloring: bool,
    #[serde(default = "yes")]
    pub draw_mode: bool,
    #[serde(default = "yes")]
    pub screen_mode: bool,
}

impl Default for ToolbarShow {
    fn default() -> Self {
        Self { fill_stroke: true, coloring: true, draw_mode: true, screen_mode: true }
    }
}

impl ToolbarShow {
    /// The controls as (`toolbar.show` name, label, icon), in the Show section's order.
    pub const CONTROLS: [(&'static str, &'static str, &'static str); 4] = [
        ("fillStroke", "Fill and Stroke Controls", "dc-stroke"),
        ("coloring", "Coloring Controls", "dc-gradient"),
        ("drawMode", "Draw Mode Controls", "dc-draw-normal"),
        ("screenMode", "Screen Mode Controls", "dc-screen-mode"),
    ];

    /// The flag of the control named `name`.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut bool> {
        match name {
            "fillStroke" => Some(&mut self.fill_stroke),
            "coloring" => Some(&mut self.coloring),
            "drawMode" => Some(&mut self.draw_mode),
            "screenMode" => Some(&mut self.screen_mode),
            _ => None,
        }
    }

    pub fn get(self, name: &str) -> bool {
        let mut s = self;
        s.get_mut(name).is_some_and(|on| *on)
    }

    pub fn json(self) -> serde_json::Value {
        serde_json::json!({"fillStroke": self.fill_stroke, "coloring": self.coloring, "drawMode": self.draw_mode, "screenMode": self.screen_mode})
    }
}

/// The toolbars Edit Toolbar changed: each one is `None` while it is as it ships.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolbarEdits {
    #[serde(default)]
    pub basic: Option<Vec<ToolbarCategory>>,
    #[serde(default)]
    pub advanced: Option<Vec<ToolbarCategory>>,
    /// The saved layout version. An omitted field defaults to 0 for legacy migration.
    /// An invalid value uses the current version and skips the legacy rewrite.
    #[serde(default, deserialize_with = "deserialize_toolbar_edits_version")]
    pub version: u32,
}

/// Read a saved unsigned 32-bit integer. Use the current version for invalid values so toolbar
/// groups still load and skip the legacy rewrite.
fn deserialize_toolbar_edits_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(Value::deserialize(d)?.as_u64().and_then(|v| u32::try_from(v).ok()).unwrap_or(crate::edit_toolbar::EDITS_VERSION))
}

impl Default for ToolbarEdits {
    fn default() -> Self {
        Self { basic: None, advanced: None, version: crate::edit_toolbar::EDITS_VERSION }
    }
}

/// An omitted [`UiState::toolbar_edits`] represents the version 0 shipped toolbars. Basic counts
/// as having split its old Ellipse group, so [`crate::edit_toolbar::move_circle_strip`] can check
/// whether to migrate a torn-off strip.
fn missing_toolbar_edits() -> ToolbarEdits {
    ToolbarEdits { basic: None, advanced: None, version: 0 }
}

/// A group of panels dragged out of the dock, as files from before the canvas joined the panel
/// layout saved it: it floated as a stack of tabs, one panel shown.
///
/// Groups sharing a `column` floated as one set, stacked top to bottom in list order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FloatingPanels {
    /// Panel ids (`window.panel`), in tab order.
    pub panels: Vec<String>,
    /// The tab shown.
    #[serde(default)]
    pub active: usize,
    /// Top-left corner in screen points.
    pub pos: [f32; 2],
    /// A width the group was given (the Tabs panel sized over its text), else its panels' own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    /// The set this group is stacked in with others (the same number), top to bottom in list
    /// order; none when it floats on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// Collapsed to its tabs (a double-click on a tab), its panel hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// Docked as a column of the dock (with the rest of its set) instead of floating: the columns
    /// stand left of the icon column, 1 next to it, counting left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docked: Option<u32>,
}

/// Drop a floating position of the Control bar that isn't a number (a hand-edited preferences
/// file or workspace).
pub fn sanitize_toolbar_pos(toolbar_pos: &mut Option<[f32; 2]>) {
    if toolbar_pos.is_some_and(|p| !p.iter().all(|v| v.is_finite())) {
        *toolbar_pos = None;
    }
}

impl UiState {
    /// Checks whether the first notice drawn, or the status text when there are no notices, matches `notice`.
    pub(crate) fn status_starts_with(&self, notices: &[String], notice: &str) -> bool {
        notices
            .first()
            .or_else(|| self.status_command_warnings.as_ref().filter(|(status, _)| *status == self.status).and_then(|(_, warnings)| warnings.first()))
            .unwrap_or(&self.status)
            == notice
    }

    pub(crate) fn insert_note_slot(&mut self, index: usize) {
        if index < self.status_startup_note_text.len() {
            self.status_startup_note_text.insert(index, None);
        }
    }

    pub(crate) fn remove_note_slot(&mut self, index: usize) {
        if index < self.status_startup_note_text.len() {
            self.status_startup_note_text.remove(index);
        }
    }

    /// Clear transient state after loading saved preferences.
    pub fn sanitized(mut self) -> Self {
        self.tools_drawer = false;
        self.drawer_toolbar = None;
        crate::custom_toolbars::sanitize(&mut self.custom_toolbars);
        self.palette_open = false;
        self.status.clear();
        self.open_panel = None;
        if self.group_tool.len() != vectorcraft_tools::TOOL_GROUPS.len() {
            self.group_tool = UiState::default().group_tool;
        }
        sanitize_toolbar_pos(&mut self.control_bar_float_pos);
        let before_circle_slot = self.toolbar_edits.version < crate::edit_toolbar::EDITS_VERSION;
        let split_circle_group = crate::edit_toolbar::sanitize(&mut self.toolbar_edits);
        // `read_preferences` converted the file's older layouts already; this covers a state read
        // any other way. What it reports lost was dropped there.
        let _ = crate::layout_migration::migrate_ui(&mut self);
        crate::panel_docking::reconcile(&mut self);
        self.workspaces.sanitize();
        if split_circle_group.contains(&true) {
            crate::edit_toolbar::move_circle_strip(&mut self);
        }
        if before_circle_slot {
            crate::edit_toolbar::copy_circle_choice(&mut self.tools_last_used, &self.toolbar_edits, self.toolbar_advanced);
            for record in self.workspaces.records.values_mut().chain(self.workspaces.edited.values_mut()) {
                crate::edit_toolbar::copy_circle_choice(&mut record.tools_last_used, &self.toolbar_edits, record.toolbar_advanced);
            }
        }
        // A file from before the shortcut sets: its overrides, set name and holds become the sets.
        let legacy = std::mem::take(&mut self.legacy_shortcuts);
        if !legacy.is_empty() {
            self.shortcut_sets = crate::keymap::stored::legacy(&legacy.overrides, legacy.set.as_deref(), &legacy.holds);
        }
        crate::shortcut_editor::clean_saved_sets(&mut self.shortcut_sets);
        self
    }

    /// The shell's screen mode for [`Self::screen_mode`]'s number: Presentation (3) is full screen
    /// with the reveal off, which the frame passes to the shell beside this.
    pub fn screen_mode(&self) -> ScreenMode {
        match self.screen_mode {
            0 => ScreenMode::Standard,
            1 => ScreenMode::FullScreenWithMenuBar,
            _ => ScreenMode::FullScreen,
        }
    }

    /// Whether the screen mode is Presentation Mode: the body only, and Tab reveals nothing.
    pub fn presenting(&self) -> bool {
        self.screen_mode >= 3
    }

    /// Takes the mode the shell moved to (its screen-mode commands, a reveal's end); a move also
    /// leaves Presentation Mode, which the shell knows only as full screen.
    pub fn follow_screen_mode(&mut self, mode: ScreenMode) {
        self.screen_mode = match mode {
            ScreenMode::Standard => 0,
            ScreenMode::FullScreenWithMenuBar => 1,
            _ => 2,
        };
    }
}

impl PartialEq for UiState {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Default for UiState {
    /// The interface of a first start.
    fn default() -> Self {
        Self {
            legacy_language: None,
            legacy_window: None,
            first_start: true,
            brightness: Brightness::MediumDark,
            dock_workspace: std::sync::Arc::new(crate::panel_docking::default_workspace(&[])),
            float_rects: Default::default(),
            tools_last_used: Default::default(),
            strips_hidden_with: Default::default(),
            workspaces: Default::default(),
            workspace_transition: Default::default(),
            workspace_saves: Default::default(),
            workspace_units: Default::default(),
            legacy: LegacyDock::default(),
            open_panel: None,
            transient_panel: None,
            appearance_panel: Default::default(),
            stroke_panel: Default::default(),
            transparency_panel: Default::default(),
            graphic_styles_panel: Default::default(),
            symbol_picks: (0, Vec::new()),
            brush_selection: None,
            brushes_view: Default::default(),
            brush_options: None,
            library_selection: HashMap::new(),
            libraries_list_view: false,
            libraries_thumbnails: Default::default(),
            library_groups_closed: HashSet::new(),
            library_picks: Default::default(),
            library_search: String::new(),
            color_settings_scroll: false,
            find_font_in: String::new(),
            font_studio: None,
            font_studio_view: Default::default(),
            font_drafts: Default::default(),
            font_import_error: None,
            font_import_error_export: None,
            font_import: None,
            font_import_pick: None,
            scroll_to_font_import_error: false,
            font_specimen_exports: 0,
            font_export_warnings: Default::default(),
            font_export_status: None,
            constrain_pie_angle: false,
            learn: Default::default(),
            discover: Default::default(),
            retype: Default::default(),
            learn_locate: None,
            learn_practice: Default::default(),
            learn_progress: Default::default(),
            application_frame: true,
            application_bar: true,
            control_bar: false,
            control_bar_bottom: false,
            control_bar_floating: false,
            control_bar_float_pos: None,
            control_bar_hidden_groups: Default::default(),
            toolbar_compact: false,
            toolbar_advanced: false,
            task_bar: true,
            task_bar_place: Default::default(),
            task_bar_hidden_actions: Default::default(),
            quick_pen_bar: true,
            quick_pen_bar_place: Default::default(),
            shape_modes_compound: false,
            context_locked: None,
            context_intertwine: None,
            context_artboards: None,
            context_spelling: None,
            link_statuses: Default::default(),
            toolbar_edits: ToolbarEdits::default(),
            toolbar_show: ToolbarShow::default(),
            tools_drawer: false,
            custom_toolbars: vec![],
            quick_actions: Default::default(),
            drawer_toolbar: None,
            docking_hidden_groups: Vec::new(),
            status_bar: true,
            status_bar_show: crate::chrome::StatusBarShow::CurrentTool,
            help_bar: true,
            document_bar: None,
            view: ViewFlags::default(),
            brush_key_color_pick: None,
            rearrange_placement: None,
            answering_control: false,
            group_tool: vectorcraft_tools::TOOL_GROUPS.iter().map(|g| g[0].id.to_string()).collect(),
            touch_drawing_tool: None,
            status: String::new(),
            palette_start_failed: None,
            status_sets: 0,
            status_before_work: None,
            script_print_failures: 0,
            script_print_failure_notes: Vec::new(),
            script_print_receipt: None,
            replace_font_warning: None,
            profile_defaults_warning: None,
            paste_warning: None,
            svg_source_save_warning: None,
            live_warning: None,
            last_find: None,
            find_action: None,
            status_notes: None,
            status_command_warnings: None,
            start_notices: None,
            status_print_parts: None,
            status_reveal_error: None,
            status_font_error: None,
            startup_notes: Vec::new(),
            startup_note_text: Vec::new(),
            status_startup_note_text: Vec::new(),
            status_kept: None,
            status_plugin_event: None,
            palette_open: false,
            palette_query: String::new(),
            palette_toggled: false,
            screen_mode: 0,
            rotation_escape: None,
            tiled: false,
            tile_layout: crate::canvas::TileLayout::Grid,
            floating: Vec::new(),
            tab_document: None,
            draw_mode: 0,
            home_view: RecentView::List,
            actions: crate::panels::actions::default_list(),
            action_set: None,
            actions_panel: Default::default(),
            action_include_preview: None,
            action_flipped: None,
            action_dialog_steps: None,
            script_console_selection: Selection::default(),
            recording: None,
            recording_id: 0,
            written_steps: Default::default(),
            recording_into: None,
            recording_at: None,
            recording_base: None,
            recording_tail: None,
            recording_checked: None,
            action_playback: Default::default(),
            action_playing: None,
            shortcut_sets: Default::default(),
            legacy_shortcuts: LegacyShortcuts::default(),
            touch_workspace_restore: None,
            recent_files: vec![],
            recent_keys: HashMap::new(),
            recent_looked_up: HashSet::new(),
            recent_pending: HashMap::new(),
            last_folders: HashMap::new(),
            recent_fonts: vec![],
            recent_commands: vec![],
            command_uses: Default::default(),
            favorite_fonts: vec![],
            font_sample_text: None,
            engine_prefs: Value::Null,
            original_editor: Default::default(),
            color_guide: Default::default(),
            library_panels: vec![],
            plugin_panels: Default::default(),
            plugin_presets: Default::default(),
            flattener_preview: Default::default(),
            fold_preview: Default::default(),
            color_guide_limit: String::new(),
            color_guide_plain_colors: true,
            color_guide_base: None,
            color_guide_spot: None,
            align_to: Default::default(),
            align_spacing: 0.0,
            color_panel: Default::default(),
            color_popup: Default::default(),
            color_mode_view: None,
            color_wheel_panel: Default::default(),
            color_themes_panel: Default::default(),
            color_guide_panel: Default::default(),
            gradient_panel: Default::default(),
            swatches_panel: Default::default(),
            swatch_options: None,
            new_swatch: None,
            color_wheel: Default::default(),
            swatches_show_recent_colors: true,
            swatches_popup_show_recent_colors: true,
            svg_options: Value::Null,
            svg_options_generation: 0,
            svg_options_written: 0,
            export_as_last: None,
            place_link: true,
            place_import_options: true,
            text_import: Value::Null,
            pending_fonts: vec![],
            pending_font_answer: None,
            stopped_plugin: None,
            proof_setup: None,
            dialog_search: None,
            links_search: None,
            dxf_options: Value::Null,
            eps_options: Value::Null,
            hpgl_options: Value::Null,
            cut: Value::Null,
            recolor_preserve: Value::Null,
            rearrange_artboards_spacing: Value::Null,
            dxf_import: Value::Null,
            psd_import: Value::Null,
            home: None,
            home_document: None,
            trace_hold_source: None,
            trace_hold_viewport: egui::ViewportId::ROOT,
            trace_ignore_sampler: None,
            layers_panel: Default::default(),
            navigator_panel: Default::default(),
            attributes_panel: Default::default(),
            layers_ui: Default::default(),
            artboards_ui: Default::default(),
            history_ui: Default::default(),
            action_studio_ui: Default::default(),
            info_hide_options: false,
            doc_info: Default::default(),
            links: Default::default(),
            swatches_view: Default::default(),
            graphic_styles_view: Default::default(),
            symbols_view: Default::default(),
            image_trace_advanced: true,
            image_trace_preview: true,
            glyphs_panel: Default::default(),
            fonts_panel: Default::default(),
            glyphs_font: None,
            glyphs_marked: None,
            font_filters: Default::default(),
            character_hide_options: false,
            character_font_height: false,
            snap_to_glyph_options: false,
            snap_to_glyph_reveal: false,
            paragraph_hide_options: false,
            tabs_panel: Default::default(),
            text_styles: Default::default(),
            properties_panel: Default::default(),
            transform_panel: Default::default(),
            parametric_shape_resize: None,
            find_replace_art_panel: Default::default(),
            search_replace_panel: Default::default(),
            color_fields: Default::default(),
            parallel_offset_shown_pass: None,
            isolation_dim_drag: None,
            isolation_dim_shown: false,
            parallel_offset_preview: None,
            path_length_panel: Default::default(),
            hidden_parts: BTreeSet::new(),
            popup_views: Default::default(),
            bar_popovers: Default::default(),
            paint_popover: None,
            paint_popover_size: Default::default(),
            image_trace_panel: Default::default(),
            asset_export_panel: Default::default(),
            pattern_options_panel: Default::default(),
            svg_interactivity_panel: Default::default(),
            svg_source_editor: Default::default(),
            css_properties_panel: Default::default(),
            preflight_panel: Default::default(),
            trace_pick_clicks: 0,
            trace_pick_stale: false,
            context_menu_at: None,
        }
    }
}

fn yes() -> bool {
    true
}

fn no_rect() -> egui::Rect {
    egui::Rect::NOTHING
}

/// Seconds between two in-line looks at the system clipboard for `VectorcraftApp::system_paste`,
/// where no probe thread looks for the app.
pub(crate) const SYSTEM_CLIPBOARD_POLL: f64 = 0.25;

/// How often the font catalog looks for fonts a font manager activated while the app stays in
/// front (#2576).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const FONT_INSTALL_POLL: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_view_flags_without_object_centers_load_with_it_off() -> serde_json::Result<()> {
        let mut view = ViewFlags { grid: true, edges: false, trim_view: true, object_centers: true, ..Default::default() };
        let mut saved = serde_json::to_value(&view)?;
        assert_eq!(saved.as_object_mut().and_then(|flags| flags.remove("object_centers")), Some(serde_json::Value::Bool(true)));
        let restored: ViewFlags = serde_json::from_value(saved)?;
        view.object_centers = false;
        assert_eq!(restored, view);
        Ok(())
    }

    #[test]
    fn font_import_error_does_not_persist_in_preferences() -> serde_json::Result<()> {
        let ui = UiState { font_import_error: Some("Could not show the save dialog.".into()), ..Default::default() };
        let saved = serde_json::to_value(&ui)?;
        let restored: UiState = serde_json::from_value(saved)?;
        assert!(restored.font_import_error.is_none());
        Ok(())
    }

    /// An infinite canvas zooms past a standard canvas's stops in both directions and stops at its
    /// own range; a standard canvas keeps its range.
    #[test]
    fn an_infinite_canvas_steps_past_the_standard_zoom_range() {
        let infinite = CanvasKind::Infinite;
        let (min, max) = infinite.zoom_range();
        assert!(next_zoom(640.0, true, None, infinite, false) > 640.0, "zooms in past 64,000%");
        assert!(next_zoom(0.0313, false, None, infinite, false) < 0.0313, "zooms out past 3.13%");
        assert_eq!(next_zoom(640.0, true, None, CanvasKind::Standard, false), 640.0, "a standard canvas stops at 64,000%");
        assert_eq!(next_zoom(max, true, None, infinite, false), max, "the greatest zoom stays");
        assert_eq!(next_zoom(min, false, None, infinite, false), min, "the least zoom stays");
        assert_eq!(zoom_label(min, None), "0.0001%", "the least zoom does not read 0%");
        assert_eq!(zoom_label(0.005, None), "0.5%");
        assert_eq!(zoom_label(0.0313, None), "3.13%", "a zoom of 1% or more keeps two decimals");
        // Every step stays in the range and moves the way asked.
        let mut z = 1.0;
        for _ in 0..INFINITE_RUNGS.len() {
            let up = next_zoom(z, true, None, infinite, false);
            assert!(up >= z && up <= max, "{z} → {up}");
            z = up;
        }
        assert_eq!(z, max, "stepping in reaches the greatest zoom");
        let saved = vectorcraft_engine::doc::SavedView { name: "Far".into(), center: Point::new(3.0e8, 0.0), zoom: 5000.0, rotation: 0.0 };
        assert_eq!(View::saved(&saved, infinite).map(|v| v.zoom), Some(5000.0));
        assert_eq!(View::saved(&saved, CanvasKind::Standard).map(|v| v.zoom), Some(640.0));
    }

    #[test]
    fn large_canvas_zoom_allows_stepping_down_to_0_31_percent() {
        assert_eq!(next_zoom(0.0313, false, None, CanvasKind::Standard, true), 0.025);
        assert_eq!(next_zoom(0.025, false, None, CanvasKind::Standard, true), 0.01667);
        assert_eq!(next_zoom(0.00417, false, None, CanvasKind::Standard, true), 0.00313);
        assert_eq!(next_zoom(0.00313, false, None, CanvasKind::Standard, true), 0.00313);
        assert_eq!(next_zoom(0.00313, true, None, CanvasKind::Standard, true), 0.00417);
    }
}
