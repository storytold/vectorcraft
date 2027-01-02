use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;
pub use vectorcraft_ui_dialogs::caches::ArtboardThumbsCache;

use craft_geom::{BezPath, Point, Vec2};
use serde_json::Value;
use vectorcraft_doc::NodeId;

use super::{canvas, render_worker};
use crate::menus::model::InputPass;

/// What the active tool last heard of the pointer resting or moving over the canvas.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum ToolHover {
    /// The canvas does not have the pointer.
    #[default]
    None,
    /// The canvas got the pointer back or the hover's view settings changed. The tool gets a new
    /// hover once the view is still.
    Pending,
    /// The tool got a hover with these view settings.
    Picked {
        screen: Option<vectorcraft_tools::ScreenFrame>,
        hide_templates: bool,
        anchor_labels: bool,
        corner_widgets: bool,
        outline: bool,
        /// The object isolation mode shows.
        isolation: Option<NodeId>,
        /// The stroke settings ([`vectorcraft_effects::stroke::trim_key`]).
        trim: u64,
        mods: vectorcraft_tools::Mods,
    },
}

impl ToolHover {
    pub(crate) fn picked(view: vectorcraft_engine::ViewInfo, session: &vectorcraft_engine::Session, mods: vectorcraft_tools::Mods) -> Self {
        let anchor_path_labels = session.prefs.anchor_path_labels;
        Self::Picked {
            screen: view.screen,
            hide_templates: view.hide_templates,
            anchor_labels: anchor_path_labels && view.smart_guides && !view.pixel_preview,
            corner_widgets: view.corner_widgets,
            outline: view.outline,
            isolation: session.active().and_then(|st| st.isolation),
            trim: vectorcraft_effects::stroke::trim_key(),
            mods: vectorcraft_tools::Mods { ctrl: false, ..mods },
        }
    }
}

/// The outline of the object under the pointer in document units.
#[derive(Clone)]
pub(crate) struct Hovered {
    pub path: BezPath,
    pub color: egui::Color32,
}

#[derive(PartialEq, Eq)]
pub(crate) struct HoverOutlineKey {
    pub doc: (u64, u64),
    pub object: NodeId,
    pub templates_hidden: bool,
    pub guides_hidden: bool,
    /// The outline of type has the baselines of all its lines, as the Type tools show it.
    pub baselines: bool,
}

/// The current hover target's geometry, including when it is too large to outline.
#[derive(Default)]
pub(crate) struct HoverOutlineCache(RefCell<Option<(HoverOutlineKey, Option<Hovered>)>>);

impl HoverOutlineCache {
    pub fn resolve(&self, key: HoverOutlineKey, build: impl FnOnce() -> Option<Hovered>) -> Option<Hovered> {
        if let Some((kept, outline)) = &*self.0.borrow()
            && *kept == key
        {
            return outline.clone();
        }
        let outline = build();
        self.0.replace(Some((key, outline.clone())));
        outline
    }

    pub fn clear(&self) {
        self.0.take();
    }
}

/// Cached canvas raster.
pub struct CanvasCache {
    /// A contour drawn with its first stop in the most recent full canvas frame.
    pub(crate) contour_fallback: bool,
    /// A contour gradient drawn at a lower resolution than the view's
    /// ([`vectorcraft_render::FrameStats::contour_reduced`]) in the most recent full canvas frame that
    /// was not a frame of an interaction, or in one since.
    pub(crate) contour_reduced: bool,
    pub renderer: vectorcraft_render::Renderer,
    pub texture: Option<egui::TextureHandle>,
    pub key: Option<CacheKey>,
    /// The document the frame shown was rendered from, and the options it was rendered with, with
    /// [`Self::key`]: when only the document changes, the canvas renders again only where it
    /// changed, measured by [`Self::renderer`], which drew it ([`vectorcraft_render::Renderer::changed`]).
    pub shown: Option<(std::sync::Arc<vectorcraft_doc::Document>, vectorcraft_render::RenderOptions)>,
    pub last_ms: f64,
    /// The frame shown drew raster effects from rasters made before their objects moved, or at a
    /// drag's lower resolution ([`vectorcraft_render::FrameStats::moved`]): the next frame outside
    /// an interaction runs them again, on the worker when there is one.
    pub moved: bool,
    /// The frame shown was rendered on the worker: an interaction's frames stay there
    /// ([`canvas::show`]).
    pub from_worker: bool,
    /// The frame shown drew art in a way that depends on its size, or a part of it drawn again on
    /// this thread would not have matched the frame around it. Edits that reach the affected area
    /// render whole, on the worker when the frame is heavy ([`canvas::show`]).
    pub whole_frames: bool,
    /// The shown web frame can still be patched outside this enclosure in its own raster pixels.
    /// Present only when all frame-size-dependent output has a known bound.
    pub view_sized_bounds: Option<craft_geom::Rect>,
    /// Scratch rendering for web patches and Color Picker, and the last UI patch's cost.
    pub(crate) patch_renderer: Option<PatchCache>,
    /// The frame shown holds pixels the worker copied from its last frame, or drew from a drag's
    /// layers ([`canvas::render_job`]), and when it was shown (seconds, egui's input time): it
    /// renders whole once it has been shown for [`canvas::STILL_SECS`] with the view unmoved.
    pub reused: Option<f64>,
    /// The frame shown leaves out a CMYK image there wasn't enough memory for the inks of, and when
    /// it was shown (seconds, egui's input time): it renders whole again after
    /// [`canvas::INKS_RETRY_SECS`], and for an edit.
    pub(crate) no_inks: Option<f64>,
    /// The frame shown before isolation mode last changed ([`canvas::IsolationFrame`]).
    pub(crate) isolation_frame: Option<canvas::IsolationFrame>,
    /// Set in the web build, which has no render worker: while the view changes on a document whose
    /// last render took more than 8 ms, the canvas draws the frame shown reprojected and renders
    /// once the view has been still for [`canvas::STILL_SECS`].
    pub waits_for_still: bool,
    /// The cache key the canvas last asked for and when it first asked for its view (seconds,
    /// egui's input time), kept while [`Self::waits_for_still`] is set.
    pub still: Option<(CacheKey, f64)>,
    /// The low-resolution frame that covers the parts of the canvas the frame shown leaves
    /// uncovered while it is drawn for a view it was not rendered for ([`canvas::Fill`]).
    pub fill: Option<canvas::Fill>,
    /// The thread that renders [`Self::fill`], beside [`Self::worker`]. None on wasm, which has no
    /// fill.
    pub fill_worker: Option<render_worker::Worker>,
    pub worker: Option<render_worker::Worker>,
    pub worker_started: bool,
    /// The slices as laid out for the document revision and what the art draws with from outside
    /// the document: the canvas draws them every frame.
    pub slices: Option<SliceCache>,
    /// The art the auto slices of [`Self::slices`] cover, brush art and effects included.
    pub slice_reach: Option<SliceReach>,
    /// The print tiling's pages for the document revision, PPD file stamp and live art inputs (View → Show Print Tiling).
    pub print_tiling: Option<PrintTilingCache>,
    /// When the cached tiling last failed, for bounded retries of an unchanged PPD.
    pub print_tiling_failed: Option<crate::print::PpdInstant>,
    pub(crate) print_ppd_watch: crate::print::PpdWatch,
    /// The gap lines View → Show Live Paint Gaps draws for (document uid, revision).
    pub live_paint_gaps: Option<LivePaintGapsCache>,
    /// The guides View → Show Font Metric Guides draws. A frame that does not draw them drops them.
    pub metric_guides: Option<MetricGuidesCache>,
    /// Why documents on screen show no font metric guides, one reason for each, the last one given at the end.
    pub(crate) guide_errors: Vec<GuideError>,
    /// Type → Find Font's list of the document's fonts and whether the document misses one, for a
    /// version of the document's content and of the available fonts: the dialog reads them every
    /// frame.
    pub find_font: Option<FindFontCache>,
    /// The missing fonts of each document whose Missing Fonts dialog waits to open, for a version of
    /// the document's content and of the available fonts: the frame that checks whether a dialog
    /// waits and the frame's pump that opens it read the same list.
    pub missing_fonts: Vec<MissingFontsCache>,
    /// The marks Type → Show Hidden Characters drew on each text object in the last frame. A frame
    /// that does not draw them drops them ([`canvas::show`]).
    pub hidden_chars: canvas::marks::HiddenChars,
    /// The words Edit › Spelling › Auto Spell Check underlined on each text object in the last
    /// frame; dropped while it is off.
    pub spelling: canvas::marks::SpellingMarks,
    /// The active document's visible text objects for (document uid, revision), which Show Hidden
    /// Characters and Auto Spell Check draw over. A pass that draws neither drops them
    /// ([`canvas::marks::marks_in`]).
    pub text_nodes: canvas::marks::TextNodes,
    /// What live-effect plug-ins show besides geometry, for the frame shown
    /// ([`canvas::plugin_overlays`]).
    pub plugin_overlays: Option<canvas::plugin_overlays::PluginOverlays>,
    /// The Hand, Zoom and Rotate View tools the Space key and its chords lend the canvas, between
    /// passes; the tool adapter takes it out for its call and puts it back.
    pub momentary: Option<craft::ui::canvas::Momentary>,
    /// What took the keys from the type being edited ([`crate::type_editing::keep_keys`]).
    pub(crate) type_keys_away: crate::type_editing::KeysAway,
    pub hand: Option<craft::ui::canvas::HandTool>,
    /// The selected Zoom tool keeps its press and drag rectangle between canvas passes.
    pub zoom_tool: Option<craft::ui::canvas::ZoomTool>,
    /// The selected Rotate View tool keeps its press angle and view between canvas passes.
    pub(crate) rotate_view_tool: Option<canvas::RotateViewCanvasTool>,
    /// Whether the last `tool_adapter::run` pass ran the selected `rotateView` tool branch.
    pub(crate) rotate_view_ran: bool,
    /// [`VectorcraftApp::selection_box`] for (document uid, revision, Use Preview Bounds and
    /// Measure Type by Glyph Bounds), with the stroke trimming key for preview bounds, and for
    /// Keep Bounding Box Square to the Page.
    pub selection_box: Option<((SelectionBoxKey, bool), Option<vectorcraft_doc::OrientedBox>)>,
    /// [`VectorcraftApp::key_object_box`], keyed as `selection_box` is.
    pub(crate) key_object_box: Option<KeyObjectBoxCache>,
    /// [`VectorcraftApp::selection_angle`] for (document uid, revision), while Keep Bounding Box
    /// Square to the Page is on.
    pub(crate) selection_angle: Option<((u64, u64), f64)>,
    /// The page-aligned panel readout, keyed as `selection_box` is without the last preference.
    pub selection_page_bounds: Option<(SelectionBoxKey, Option<vectorcraft_effects::preview::PageBoundsReadout>)>,
    /// [`VectorcraftApp::selection_bounds`] for (document uid, revision).
    pub selection_bounds: Option<((u64, u64), Option<craft_geom::Rect>)>,
    /// Where the Contextual Task Bar hung on the last pass, with the document's uid: a live font preview holds it
    /// there, as the preview changes the selection's bounds under the open list ([`canvas::task_bar::offered`]).
    pub task_bar_anchor: Option<(u64, Vec<craft_geom::Point>)>,
    /// Selection descriptions and announcements, kept with each open document.
    pub(crate) selection_descriptions: HashMap<u64, canvas::SelectionDescription>,
    /// The last live canvas's document, so returning to a visited tab announces its selection.
    pub(crate) selection_document_uid: Option<u64>,
    /// The selection's outlines, anchors and dots the canvas drew last ([`canvas::selection::SelectionMarks`]).
    pub(crate) selection_marks: Option<canvas::selection::SelectionMarks>,
    /// The object center marks of the current window.
    pub(crate) object_centers: Option<canvas::selection::ObjectCenters>,
    /// By document uid: what the panes of the documents other than the current one draw their marks from
    /// ([`canvas::marks::PaneMemos`]).
    pub(crate) pane_memos: HashMap<u64, canvas::marks::PaneMemos>,
    /// By document uid and view number: what the windows other than the current one draw their marks from, for the part
    /// of the document each shows ([`canvas::marks::WindowMemos`]).
    pub(crate) window_memos: HashMap<(u64, u32), canvas::marks::WindowMemos>,
    /// [`VectorcraftApp::content_bounds_of`] for (document uid, revision), one entry for each open document.
    pub content_bounds: Vec<((u64, u64), Option<craft_geom::Rect>)>,
    /// Drawing snapshots corresponding to the values in `content_bounds`.
    pub(crate) content_bounds_sources: HashMap<u64, ContentBoundsSource>,
    /// Whether the 3D and Materials panel's Export 3D Object and Expand as Wireframes buttons are available (a
    /// selected object has a 3D effect that `assets.add3D` exports) for (document uid, revision).
    pub three_d_exportable: Option<((u64, u64), bool)>,
    /// The render settings of the selected objects' 3D effects, which the 3D and Materials panel shows, for (document
    /// uid, revision).
    pub(crate) three_d_renders: Option<((u64, u64), crate::panels::three_d::Renders)>,
    /// Whether the 3D and Materials panel's Clear Material button is available for (document uid, revision).
    pub(crate) three_d_clearable: Option<((u64, u64), bool)>,
    /// The Transform panel's Align to Pixel Grid state (on, off or mixed, and whether every
    /// selected object can be aligned) for (document uid, revision).
    pub pixel_aligned: Option<((u64, u64), Option<PixelAligned>)>,
    /// The symbol instances in the selection and its groups, for (document uid, revision): the
    /// Properties and Symbols panels read them every frame.
    pub symbol_instances: Option<((u64, u64), SymbolInstances)>,
    /// [`CacheKey::plugins`] by document uid, with the plug-in revision
    /// ([`vectorcraft_render::effects::plugin_revision`]) it was last checked at.
    pub plugin_keys: std::collections::HashMap<u64, (u64, u64)>,
    /// [`CacheKey::fonts`] by document uid, with the layout inputs
    /// ([`vectorcraft_text::shared_layout_inputs`]) it was last checked at.
    pub font_keys: std::collections::HashMap<u64, (u64, u64)>,
    /// [`CacheKey::stand_ins`] by document uid, with the revision
    /// ([`vectorcraft_doc::placed_document::stand_ins_revision`]) it was last checked at.
    pub stand_in_keys: std::collections::HashMap<u64, (u64, u64)>,
    /// [`CacheKey::placed`] by document uid ([`canvas::raster::placed_key`]).
    pub placed_keys: std::collections::HashMap<u64, PlacedKey>,
    /// The view the canvas last drew and when it last changed (egui's input time): while it moves,
    /// the canvas doesn't hit-test the art under the pointer ([`canvas::hover_wait`], #2452).
    pub view_moved: Option<(canvas::ViewKey, f64)>,
    /// Whether the active tool's last hover still fits the view under the pointer.
    pub(crate) tool_hover: ToolHover,
    /// The cursor the active tool last gave over the canvas, with the tool and the modifier keys
    /// it was for: kept while the view moves.
    pub hover_cursor: Option<(&'static str, vectorcraft_tools::Mods, vectorcraft_tools::Cursor)>,
    /// The object the Eyedropper's or a Type tool's click at the pointer would act on, which the
    /// canvas outlines, with what it was found for: finding it again, which can sample a color or
    /// walk a long path, waits until one of those changes.
    pub hover_object: Option<(canvas::HoverObjectKey, Option<vectorcraft_tools::HoverTarget>)>,
    /// The current target's outline, before it is projected into the canvas view.
    pub(crate) hover_outline: HoverOutlineCache,
    /// Where the press of the gesture running on the canvas landed, in document points: a move carried out of the
    /// canvas drops its art there relative to the pointer (`canvas::drops`).
    pub grab: Option<Point>,
    /// Art this gesture carried off the canvas has shown a copy, which Alt-Drag Keeps the Copy When Alt Is Released
    /// First keeps: its drop on another view of its document copies with Alt up too (`canvas::drops`).
    pub(crate) kept_copy: bool,
    /// Backquote was held with the Selection tool at the running gesture's last drag or release, so its move shifts the
    /// patterns and leaves the objects in place: it takes no art to another document or app (`canvas::drops`).
    pub(crate) moves_patterns: bool,
    /// The uid of the document a tab rest showed while art carried off the canvas waits over it: only its canvas takes
    /// the art, so a target closed or left by other means carries nothing (`canvas::drops`).
    pub carry_target: Option<u64>,
    /// The press that can take art out of the app's windows, and the system's drag of it (`canvas::drag_out`).
    pub(crate) drag_out: canvas::drag_out::DragOutState,
    /// Where a library text held over the canvas goes into the type under it (`canvas::drops`).
    pub(crate) type_places: vectorcraft_tools::text::TypePlaces,
    /// The window with the pane that would take the art carried off the canvas, the main window's frame it was held
    /// over it in, and the cursor that says what a release there does (`canvas::drops`).
    pub carry_cursor: Option<(egui::ViewportId, u64, craft::behavior::CursorIcon)>,
    /// The last drag the tool was sent and the screen point it was at: when the view scrolls under the held
    /// pointer, the drag goes on at that point in the scrolled view.
    pub last_drag: Option<(egui::Pos2, vectorcraft_tools::PointerEvent)>,
    /// Where in the document the pointer came to rest during a press of a tool that works on while the button is held
    /// (Twirl, Pucker, Bloat), the view it rests in, and for how long it has rested there, in seconds.
    pub brush_rest: Option<(Point, canvas::ViewKey, f64)>,
    /// The press the tool works on is the one the canvas gave it, not one a control request (`ui.pointer`) sent while
    /// the button was down: only the canvas's own press gets the time the button is held.
    pub brush_press: bool,
    /// Escape cancelled the tool's press while the button is still down: its release still sends the tool its Up,
    /// which gives back a selection tool Cmd lent.
    pub escaped_press: bool,
    /// Command IDs for the B chords a Rotate drag took. Ignore their repeats until a fresh press.
    pub drag_took: Vec<String>,
    /// The press of a tool that samples the screen when it is let go outside the window
    /// (`tool_adapter::ScreenPress`), while the button is down.
    pub(crate) screen_press: Option<canvas::ScreenPress>,
    /// Where the color of a screen pick started by such a press goes, as the tool had it at the release.
    pub(crate) screen_sample: Option<vectorcraft_engine::ScreenSample>,
    /// The open document uid and selection when a selection tool's press landed: its release makes the artboard of a
    /// new selection in that same document the active one (`tool_adapter::released_with`, #10842).
    pub press_selection: Option<(u64, Vec<vectorcraft_doc::NodeId>)>,
    /// The identity of the last pass whose pointer button events all landed on a canvas, with no other layer over it:
    /// the menus' state key leaves such a release out, unless its press came away from the canvas or the tool edits
    /// text and the release changed the caret's facts (`menus::model::last_press`).
    pub(crate) pressed_at: Option<InputPass>,
    /// The identity and button mask of the last pass with presses on an unobstructed canvas. The menus use the mask
    /// to track presses away from the canvas and to check canvas presses during text editing (`menus::model::last_press`).
    pub(crate) pointer_presses_at: Option<(InputPass, u8)>,
    /// The identity of the last pass in which the canvas or nothing had the focus, so that the canvas or the app's
    /// shortcuts took its keys: the menus' state key leaves those keys out (`menus::model::last_press`).
    pub(crate) keys_at: Option<InputPass>,
    /// The identity of the last pass in which the Type tool's editor held the focus, so that the edit took its keys:
    /// the menus check what those keys changed in the text (`menus::model::last_press`).
    pub(crate) type_keys_at: Option<InputPass>,
    /// The Type tool's editor the last canvas pass showed ([`crate::type_editing::show`]), `None` while no type is
    /// edited. Its focus is the canvas's own, wherever the caret is.
    pub(crate) type_editor: Option<egui::Id>,
    /// Text was typed in the first pass of an edit a script's run left ([`crate::type_editing::show`]): until the next
    /// frame's input, the keys that typed it, and those with AltGr held, run no command. It holds those keys' places and
    /// the right Alt key's state during that pass: a chord can run after the pass ran again, which has none of its events.
    pub(crate) typed_first_text: Option<crate::shortcuts::FirstText>,
    /// The touch held still on the canvas, and the Context widget it opened ([`canvas::context_widget`]).
    pub(crate) touch_hold: canvas::context_widget::TouchHold,
    /// The host's Caps Lock state at the last canvas pass, which `VectorcraftApp::follow_caps_lock` compares with the
    /// next reading; `None` before the first pass.
    pub host_caps_lock: Option<bool>,
    /// The theme's standard handle side (`size.handle.md`) at the last canvas pass, which the bounding box's handles
    /// are drawn from: the tools take the handles at the same size (`VectorcraftApp::view_info`). `None` before the
    /// first pass.
    pub theme_handle_side: Option<f32>,
    /// The widths of the strips the scroll bars take along the canvas's right and bottom edges at the last canvas
    /// pass (zero in the screen modes without scroll bars), which the tools' screen frame carries
    /// (`VectorcraftApp::screen_frame`).
    pub scroll_bar_strips: (f32, f32),
    /// A press on the canvas committed a panel field's running preview before the tool took the press, as the field's
    /// commit came first in production: the field's own commit later in the pass has nothing left to run.
    pub committed_preview: bool,
    /// The keys of this frame for the tool's on-canvas value box, in their order, until the tool pass takes them.
    pub(crate) value_keys: Vec<canvas::value_box::ValueKey>,
    /// The arrivals and command IDs of pastes already typed by the box.
    pub(crate) value_pastes: Vec<(f64, String)>,
    /// The arrivals and command IDs of the Select All, Copy and Cut keys the box has read, each with whether the box
    /// took it (it does not while it shows no value).
    pub(crate) value_edits: Vec<(f64, String, bool)>,
    /// The text the box's Copy or Cut put on the clipboard in this pass, which a paste after it in the pass types.
    pub(crate) value_copied: Option<String>,
    /// The pastes into the value box that wait for the clipboard's text.
    pub(crate) value_reads: canvas::value_box::ValueReads,
    /// What a screen reader was last told of the value box.
    pub(crate) value_said: Option<canvas::value_box::Said>,
    /// What the Contour bar's Distance edit in progress began with; `None` outside one.
    pub(crate) contour_edit: Option<canvas::contour_bar::DistanceEdit>,
    /// The fonts Compare Fonts shows a text in, over the canvas; `None` while none are compared.
    pub(crate) font_comparison: Option<canvas::font_comparison::FontComparison>,
    /// Window › Arrange › Tile: the renders the panes of the other documents draw.
    pub panes: canvas::Panes,
    /// Window › Arrange › Float in Window: what the floating document windows keep between frames.
    pub windows: crate::doc_windows::Windows,
    /// Whether the selection holds images beside other art, for (document uid, revision): the
    /// Contextual Task Bar reads it every frame.
    pub images_with_other_art: Option<((u64, u64), bool)>,
    /// Whether the Smooth tool can work on the selection's paths, for (document uid, revision).
    pub smooth_paths: Option<((u64, u64), bool)>,
    /// Whether a selected object shows an outline for Live Paint: the Quick Actions read it on each frame.
    pub(crate) live_paint_outline: Cell<Option<LivePaintOutlineCache>>,
    /// What the Contextual Task Bar keeps of its members between passes.
    pub task_bar_members: crate::canvas::task_bar::members::MemberState,
    /// Whether the selection mixes colours, for (document uid, revision): the Properties panel's
    /// Recolor row reads it.
    pub multi_color: Option<((u64, u64), bool)>,
    /// How many objects Start Global Edit would edit, for the key the Properties panel builds.
    pub(crate) global_edit_count: Option<(crate::panels::properties::GlobalEditKey, usize)>,
    /// What the live-shape rows show, for (document uid, revision, kind of shape).
    pub shape_numbers: Option<ShapeNumbersCache>,
    /// The shape-wide edit target, for (document uid, revision).
    pub(crate) shape_edit_target: Option<((u64, u64), egui::IdSalt)>,
    /// Whether a blend is selected, for (document uid, revision): the Control bar asks every frame.
    pub(crate) blend_selected: Option<((u64, u64), bool)>,
    /// What the Control bar shows for the selected envelopes, for (document uid, revision).
    pub(crate) envelope_bar: Option<crate::dialogs::envelope::BarCache>,
    /// The selected live shapes when they are all of one kind, for (document uid, revision): the Control bar reads them
    /// every frame.
    pub(crate) selected_shapes: Option<crate::addons::shapes::SelectedShapesCache>,
    /// The corners that a live shape's Corner Radius field and a polygon's Corner select set, for
    /// (document uid, File › Revert count, revision).
    pub(crate) radius_corners: Option<RadiusCornersCache>,
    /// The selected live rectangles that the fields and selects of their corners set, for (document
    /// uid, File › Revert count, revision).
    pub(crate) selected_rectangles: Option<SelectedRectanglesCache>,
    /// The Image Trace presets, for the session's preset revision and interface language.
    pub(crate) trace_presets: Option<((u64, crate::i18n::Lang), Arc<crate::panels::image_trace::PresetList>)>,
    /// What the Image Trace panel traces, for (document uid, revision).
    pub(crate) trace_target: Option<((u64, u64), Arc<crate::panels::image_trace::Target>)>,
    /// The Repeater panel's information, for its key.
    pub(crate) repeater_info: Option<(crate::panels::repeater::InfoKey, crate::panels::repeater::SelectionInfo)>,
    /// Whether Make Repeater can run or why it refuses, for the panel's key.
    pub(crate) repeater_make: Option<(crate::panels::repeater::MakeKey, Result<(), String>)>,
    /// The source and symbol chosen in the Repeater panel, for the Repeater it shows.
    pub(crate) repeater_sources: vectorcraft_ui_dialogs::panels::repeater::sources::SourceList,
    /// The Attributes panel's values and whether they apply, for the panel's key.
    pub(crate) attributes_info: Option<(crate::panels::attributes::AttrKey, (Arc<vectorcraft_engine::cmd::AttributesInfo>, bool))>,
    /// The SVG Interactivity panel's values, for the panel's key.
    pub(crate) svg_info: Option<(crate::panels::svg_interactivity::SelKey, crate::panels::svg_interactivity::Info)>,
    /// The CSS Properties panel's code, for the panel's key.
    pub(crate) css_shown: Option<(crate::panels::css_properties::CssKey, Arc<crate::panels::css_properties::Shown>)>,
    /// The SVG Options dialog's SVG code, for every input it reads (compared with `==`).
    pub(crate) svg_code: Option<(crate::dialogs::svg_options::SvgCodeKey, Arc<str>)>,
    /// The Export for Screens dialog's artboard thumbnails, by
    /// [`artboards_key`](vectorcraft_ui_dialogs::export_for_screens::artboards_key).
    pub artboard_thumbs: Option<ArtboardThumbsCache>,
    /// The families the document uses, for the document's fonts key.
    pub document_families: Option<(FontsKey, Arc<[String]>)>,
    /// The families installed lately: the font generation, when it was asked, the families and
    /// the newest install time among them.
    pub recently_added: Option<RecentlyAddedCache>,
    /// The kerning at the Type tool's caret, for (document uid, revision, text object, byte).
    pub caret_kerning: Option<((u64, u64, NodeId, usize), f64)>,
    /// The alternates the Glyphs panel found at the selection.
    pub(crate) glyphs_found: crate::panels::glyphs::Found,
    /// The faces the Glyphs panel's positional forms come from: (document uid, revision, font
    /// generation, the selection's object and range, the selected objects).
    pub glyph_form_faces: Option<GlyphFormFacesCache>,
    /// The selected characters' outlines on the page for the alternates row: (document uid,
    /// revision, text object, range) to the quads and whether they are cut.
    pub character_quads: Option<CharacterQuadsCache>,
    /// The Tabs panel's guide line, for (document uid, text object, paragraph, revision): layout is
    /// too slow to run on every frame of a stop's drag.
    pub tabs_guide_axis: Option<TabsGuideAxisCache>,
    /// The Appearance panel's summary of the selection, which holds the document, revision and
    /// subjects it was made for.
    pub(crate) appearance_summary: Option<Arc<crate::panels::appearance::Summary>>,
    /// The Transparency panel's values of the selection and its first object, for the panel's key.
    pub(crate) transparency_state:
        Option<(crate::panels::transparency::StateKey, vectorcraft_engine::cmd::TransparencyInfo, Option<Arc<vectorcraft_doc::Node>>)>,
    /// The Navigator's view region, for (document uid, revision, View Artboard Contents Only).
    pub nav_region: Option<((u64, u64, bool), craft_geom::Rect)>,
    /// The Document Info panel's values, for (document uid, revision, selection only, options).
    pub doc_info: Option<DocInfoCache>,
    /// The Variables panel's rows, for the panel's key.
    pub(crate) variable_rows: Option<(crate::panels::variables::RowsKey, Rc<crate::panels::variables::Rows>)>,
    /// The Map Art surfaces of the 3D dialog's object.
    pub map_surfaces: Option<MapSurfacesCache>,
    /// The command palette's built rows, for the palette's build key.
    pub(crate) palette: Option<(crate::palette::BuildKey, Arc<crate::palette::Built>)>,
    /// The revision of the menus' states that `palette` has the panels' options from; none while the palette is closed,
    /// so each opening reads the options again.
    pub(crate) palette_options: Option<craft::tracked::Revision>,
    /// The preferences that `palette` has the states of its Preferences check boxes from; none while the palette is
    /// closed or lists no settings.
    pub(crate) palette_prefs: Option<Box<vectorcraft_engine::Prefs>>,
}

#[derive(Default)]
pub(crate) struct PatchCache {
    /// Allocated on demand so timing a patch does not create a renderer.
    pub renderer: Option<Box<vectorcraft_render::Renderer>>,
    /// Milliseconds spent measuring and drawing the last patch over the worker's frame. `None`
    /// before the first attempt in this cache. A time over budget keeps patches on the worker.
    pub last_ms: Option<f64>,
    /// The whole frame under that patch was slow too. Once the worker draws whole frames within
    /// the budget, one patch is measured again.
    pub slow_frame: bool,
}

/// Document UID, revision, bounds measure, and the stroke trimming key for preview bounds.
pub type SelectionBoxKey = (u64, u64, vectorcraft_effects::preview::Measure, Option<u64>);

/// The selection box cache key and the eligible key object with its measured box.
pub(crate) type KeyObjectBoxCache = ((SelectionBoxKey, bool), Option<(vectorcraft_doc::NodeId, vectorcraft_doc::OrientedBox)>);

/// [`CanvasCache::doc_info`]: (document uid, revision, selection only, whether Objects is shown
/// (and so the paths' area asked for), the Artboard tool's options, whether the installed fonts are
/// still being read) and the `document.info` result fetched for them.
pub type DocInfoCache = ((u64, u64, bool, bool, Value, bool), Arc<Value>);

/// [`CanvasCache::map_surfaces`]: the surface list or sweep error, with its cache key.
pub type MapSurfacesCache = (MapSurfacesKey, Result<Arc<Vec<vectorcraft_effects::MapSurface>>, String>);

/// What the Map Art surfaces depend on: the document's version, the 3D object and the appearance
/// item, the effect and its parameters, and stroke trimming. Compared with `==`, never hashed.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSurfacesKey {
    /// The document's uid.
    pub uid: u64,
    /// The document's revision.
    pub revision: u64,
    /// The stroke trimming key used to build the solid surfaces.
    pub trim: u64,
    /// The 3D object.
    pub object: NodeId,
    /// The appearance item the effect is on, when not the object's own.
    pub item: Option<usize>,
    /// The effect's index in its list.
    pub index: Option<usize>,
    /// The effect's id.
    pub effect: String,
    /// The effect's parameters.
    pub params: Value,
}

/// The art and artboards of one drawing snapshot. A weak reference keeps its identity distinct
/// without keeping the art alive or requiring a clone when a uniquely owned snapshot is edited.
pub(crate) struct ContentBoundsSource {
    pub doc: std::sync::Weak<vectorcraft_doc::Document>,
    pub fonts: u64,
    pub revision: u64,
    pub rect: Option<craft_geom::Rect>,
    /// The boxes of the art's objects, for the next version of the drawing.
    pub kept: vectorcraft_doc::KeptArtBounds,
}

/// [`CanvasCache::placed_keys`]: a document's [`CacheKey::placed`] and the placed-document bitmap
/// generations ([`vectorcraft_render::placed_document::generation`]) it was checked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedKey {
    /// The last generation the document was checked at.
    pub checked: u64,
    /// The document's [`CacheKey::placed`]: the generation of its first check, or of the last check
    /// that found a newly made bitmap the document may show.
    pub key: u64,
    /// The value before it last changed, and the last generation that value was checked at: no
    /// bitmap of a placed document the document shows was made between the two.
    pub before: (u64, u64),
}

/// What [`SliceCache`] was laid out for.
#[derive(Clone, Copy, PartialEq)]
pub struct SliceKey {
    /// The document's uid and revision.
    pub doc: (u64, u64),
    /// [`SliceReach::inputs`].
    pub inputs: [u64; 4],
    /// Whether an interaction was running.
    pub interaction: bool,
}

/// [`CanvasCache::slice_reach`]: [`vectorcraft_render::encode::slice_reach`] of a document, which
/// measures all of its art. A selection change keeps it, and an interaction, whose every step is a
/// new document, measures it again when it ends; its steps measure only when nothing was measured
/// before it, when the inputs changed or when the reach did not hold the art.
pub struct SliceReach {
    pub uid: u64,
    pub doc: std::sync::Weak<vectorcraft_doc::Document>,
    /// What it was measured with besides the document: the stroke trimming
    /// ([`vectorcraft_render::effects::stroke::trim_key`]), the plug-ins, the fonts and the placed
    /// files read.
    pub inputs: [u64; 4],
    /// The art shown at the time by its stroke widths, without effects and brush art.
    pub art: Option<craft_geom::Rect>,
    pub reach: Option<craft_geom::Rect>,
}

/// [`CanvasCache::slices`]: the layout of the slices.
pub type SliceCache = (SliceKey, std::sync::Arc<Vec<vectorcraft_doc::SliceArea>>);

/// [`CanvasCache::live_paint_gaps`]: the gap lines of the selected Live Paint groups of (document
/// uid, revision).
pub type LivePaintGapsCache = ((u64, u64), std::sync::Arc<Vec<vectorcraft_tools::Overlay>>);

/// [`CanvasCache::metric_guides`]: the font metric guides of a document.
pub struct MetricGuidesCache {
    /// The document's uid and revision.
    pub doc: (u64, u64),
    /// The settings that Create Font showed for the document; `None` when its saved settings placed the guides.
    pub settings: Option<vectorcraft_engine::font_metric_guides::GuideSettings<'static>>,
    /// The guides are empty when there is an error.
    pub guides: Arc<vectorcraft_engine::font_metric_guides::MetricGuides>,
    /// Why there are no guides, in English, when the settings or the glyph artboard names cannot be used for a font.
    pub error: Option<String>,
}

/// One of [`CanvasCache::guide_errors`]: the message, which leaves the status bar with its document's guides.
#[derive(Debug)]
pub(crate) struct GuideError {
    /// The document's uid.
    pub(crate) doc: u64,
    pub(crate) message: String,
    /// [`crate::state::UiState::status_sets`] after the status bar last got this message from here.
    pub(crate) sets: u64,
    /// Whether a canvas of this pass asked for the document's guides and the message still holds.
    pub(crate) current: bool,
}

/// [`CanvasCache::find_font`]: the document's fonts as `text.fonts` lists them, and whether
/// [`vectorcraft_engine::cmd::fontfiles::missing_fonts`] finds any (`None` until it is asked).
#[derive(Clone, Debug)]
pub struct FindFontCache {
    /// The document and the content and fonts the answers were worked out from.
    pub key: FontsKey,
    pub fonts: std::sync::Arc<Vec<serde_json::Value>>,
    pub missing: Option<bool>,
}

/// [`CanvasCache::missing_fonts`]: a document's `text.missingFonts` rows
/// ([`vectorcraft_engine::cmd::fontfiles::missing_font_rows`]).
#[derive(Clone, Debug)]
pub struct MissingFontsCache {
    /// The document and the content and fonts the rows were worked out from.
    pub key: FontsKey,
    pub fonts: Vec<serde_json::Value>,
}

/// A document's uid, a version of its content (compared by identity) and the font database's
/// generation ([`vectorcraft_text::FontDb::generation`]). The weak reference keeps the version's
/// allocation, so a later version is never placed at the same address while the key is kept.
#[derive(Clone, Debug)]
pub struct FontsKey {
    pub uid: u64,
    pub doc: std::sync::Weak<vectorcraft_doc::Document>,
    pub generation: u64,
}

impl PartialEq for FontsKey {
    fn eq(&self, other: &Self) -> bool {
        self.uid == other.uid && self.generation == other.generation && std::sync::Weak::ptr_eq(&self.doc, &other.doc)
    }
}

/// [`CanvasCache::pixel_aligned`]: the selected objects' Align to Pixel Grid, on or off when they
/// agree and `None` when they differ, with whether every one can be aligned.
pub type PixelAligned = (Option<bool>, bool);

/// [`CanvasCache::symbol_instances`]: the symbol instances in the selection and its groups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolInstances {
    /// Each instance's id, in the order the selection's subtrees list them.
    pub ids: Vec<vectorcraft_doc::NodeId>,
    /// One of them has appearance changes of its own (`symbol_overrides`).
    pub changed: bool,
    /// One of them has a scale, rotation or shear that Reset Transformation would change; measured
    /// on the first read.
    pub transformed: Option<bool>,
    /// The names of the symbols they are instances of, each once and sorted; found on the first
    /// read.
    pub names: Option<Vec<String>>,
    /// The symbol the selected objects share when every one is a symbol instance, blank when they
    /// are instances of different symbols, and `None` inside when nothing is selected or one is not
    /// an instance; found on the first read.
    pub shared: Option<Option<String>>,
}

/// [`CanvasCache::print_tiling`]: pages and the inputs of the completed layout.
pub type PrintTilingCache = (PrintTilingInputs, Arc<Vec<vectorcraft_pdf::TilingPage>>);

/// A paper with the Width and Height kept beside it.
pub(crate) type FirstPaper = (vectorcraft_pdf::Media, f64, f64);

/// The paper that `doc`, a document of `session` never set up for printing, takes from the session; `None` for one
/// with print settings. Printing another document can change it without a revision of this one, so what is kept of a
/// document's print layout has it in its key.
pub(crate) fn first_paper(session: &vectorcraft_engine::Session, doc: &vectorcraft_doc::Document) -> Option<FirstPaper> {
    doc.print_setup.is_none().then(|| {
        let set = session.first_print_settings();
        (set.media, set.width, set.height)
    })
}

/// Layout inputs and the last comparison of the document's held placed files.
pub struct PrintTilingInputs {
    /// The document uid and revision, PPD stamp, stroke trimming, plug-ins and font layout.
    pub(crate) key: ((u64, u64), Option<crate::print::PpdStamp>, [u64; 3]),
    pub(crate) first_paper: Option<FirstPaper>,
    /// The process-wide read revision at which the document's placed reads were last checked.
    pub(crate) checked_reads: u64,
    /// The document's full parsed files, including the files that they place.
    pub(crate) placed_reads: Vec<u64>,
}

/// [`CanvasCache::live_paint_outline`]: whether a selected object shows an outline, for (document uid,
/// revision, plug-ins, type layout inputs).
pub(crate) type LivePaintOutlineCache = ((u64, u64, u64, u64), bool);

/// What the rows of one kind of live shape show. Each number is `None` where the kind has no such number and where the
/// selected shapes differ in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeNumbers {
    /// The angle in counterclockwise degrees.
    pub angle: Option<f64>,
    /// A polygon's sides, radius and side length, a star's points and ratio, an ellipse's pie start and end angle, or a
    /// line's length.
    pub rows: [Option<f64>; 3],
    /// Whether a selected polygon has sides that are not equally long.
    pub uneven: bool,
}

/// [`CanvasCache::shape_numbers`]: what the selected live shapes share, for (document uid, revision, kind of shape).
pub type ShapeNumbersCache = ((u64, u64, std::mem::Discriminant<vectorcraft_doc::LiveShape>), ShapeNumbers);

/// The corners of the selection that one control sets, and what they share.
#[derive(Clone, Copy)]
pub(crate) struct SharedCorners {
    /// A hash of the corners.
    pub(crate) corners: u64,
    /// Whether they all have the same radius.
    pub(crate) radius: bool,
    /// Whether they all have the same kind.
    pub(crate) kind: bool,
}

/// [`CanvasCache::radius_corners`]: the corners, for (document uid, File › Revert count, revision).
pub(crate) type RadiusCornersCache = ((u64, u64, u64), SharedCorners);

/// The selected live rectangles, and what they share at each of their four corners.
#[derive(Clone, Copy)]
pub(crate) struct SharedRectangles {
    /// A hash of the rectangles.
    pub(crate) rectangles: u64,
    /// For each corner, whether they all have the same radius there.
    pub(crate) radii: [bool; 4],
    /// For each corner, whether they all have the same kind there.
    pub(crate) kinds: [bool; 4],
}

/// [`CanvasCache::selected_rectangles`]: the rectangles, for (document uid, File › Revert count, revision).
pub(crate) type SelectedRectanglesCache = ((u64, u64, u64), SharedRectangles);

/// [`CanvasCache::recently_added`]: the font generation, when it was asked, the families and the
/// newest install time among them.
pub type RecentlyAddedCache = (u64, SystemTime, Arc<[String]>, Option<SystemTime>);

/// [`CanvasCache::glyph_form_faces`]: the faces, for (document uid, revision, font generation, the
/// selection's object and range, the selected objects).
pub type GlyphFormFacesCache = ((u64, u64, u64, Option<(NodeId, usize, usize)>, Vec<NodeId>), Vec<u32>);

/// [`CanvasCache::character_quads`]: the quads and whether they are cut, for (document uid,
/// revision, text object, range).
pub type CharacterQuadsCache = ((u64, u64, NodeId, usize, usize), (Vec<[Point; 4]>, bool));

/// [`CanvasCache::tabs_guide_axis`]: the guide line, for (document uid, text object, paragraph,
/// revision).
pub type TabsGuideAxisCache = ((u64, NodeId, usize, u64), Option<(Point, Point, Vec2)>);

#[derive(Clone, Debug, PartialEq)]
pub struct CacheKey {
    pub doc: usize,
    pub revision: u64,
    /// An interaction is in progress ([`vectorcraft_render::RenderOptions::interacting`]).
    pub interacting: bool,
    /// A tool's drag on the canvas is in progress ([`vectorcraft_render::RenderOptions::dragging`]).
    pub dragging: bool,
    /// A 3D and Materials panel control's drag is previewing a change
    /// ([`vectorcraft_render::RenderOptions::three_d_draft`]).
    pub three_d_draft: bool,
    pub zoom: f64,
    pub cx: f64,
    pub cy: f64,
    pub w: u32,
    pub h: u32,
    pub outline: bool,
    pub trim: bool,
    /// View › Hide Template: template layers left out ([`vectorcraft_render::RenderOptions::hide_templates`]).
    pub templates: bool,
    /// View › Show/Hide Guides: whether guide paths are visible in the artwork raster.
    pub guides: bool,
    pub ppp: f32,
    pub hidden: Vec<u64>,
    pub rot: f64,
    /// General › Anti-aliased Artwork.
    pub anti_alias: bool,
    /// Type › Highlight Alternate Glyphs (#394).
    pub highlight_alternate_glyphs: bool,
    /// Type › Highlight Substituted Fonts.
    pub highlight_substituted_fonts: bool,
    /// General › Trim Inner Stroke Lobes on Tight Curves.
    pub trim_inner_stroke_lobes: bool,
    /// A [`vectorcraft_render::placed_document::generation`] that changes when the frame may show a
    /// newly made bitmap of a placed document ([`canvas::raster::placed_key`]). Bitmaps of files that only
    /// other documents hold leave it as it is, unless more bitmaps were made since the last check
    /// than are recorded and the document shows a placed document.
    pub placed: u64,
    /// Counts one redraw per background reading that brings at least one placed file between collections
    /// ([`crate::panels::separations::reads`]). A file can add a plate or define an ink that other files use.
    /// Zero unless Separations Preview is on and the document has images.
    pub placed_inks: u64,
    /// The plug-in revision ([`vectorcraft_render::effects::plugin_revision`]) of the last plug-in
    /// install or removal, or of the last time deferred plug-in effect stages gave results, after
    /// which the document drew a plug-in effect ([`vectorcraft_render::draws_plugin_effects`]): a
    /// frame drawn before it draws those effects as the plug-ins installed then did. 0 until then.
    pub plugins: u64,
    /// The fonts and hyphenation exceptions ([`vectorcraft_text::shared_layout_inputs`]) of their
    /// last change after which the document showed a placed document
    /// ([`vectorcraft_render::draws_placed_documents`]), whose file's type a frame drawn before it
    /// draws in the fonts there were then ([`canvas::raster::font_key`]). 0 until then. The
    /// document's own type is redrawn through the edits Type › Refresh Font List makes to it.
    pub fonts: u64,
    /// The revision ([`vectorcraft_doc::placed_document::stand_ins_revision`]) of the last change
    /// after which the document showed a placed document
    /// ([`vectorcraft_render::draws_placed_documents`]): a frame drawn before it can show art kept
    /// while a file that the placed one links to was missing. 0 until then.
    pub stand_ins: u64,
    /// View › Pixel Preview: the document pixels rendered (x0, y0, x1, y1), one per point, shown
    /// with hard edges. None: the art is rendered for the screen.
    pub pixel: Option<[i64; 4]>,
    /// Images sampled smoothly ([`vectorcraft_render::RenderOptions::smooth_images`]).
    pub smooth_images: bool,
    /// Isolation mode's group or layer ([`vectorcraft_render::RenderOptions::isolated`]).
    pub isolated: Option<u64>,
    /// General › Show Clipped Art in Isolation Mode, while something is isolated
    /// ([`vectorcraft_render::RenderOptions::clipped_art_in_isolation`]).
    pub clipped_art: bool,
    /// Tenths of a percent (`0..=1000`) for non-isolated artwork opacity in isolation mode
    /// ([`vectorcraft_render::RenderOptions::isolation_dim`]).
    pub isolation_dim: u16,
    /// Appearance of Black › On Screen › Display All Blacks as Rich Black
    /// ([`vectorcraft_render::RenderOptions::rich_black`]).
    pub rich_black: bool,
    /// Colour and style of guide paths ([`vectorcraft_render::RenderOptions::guide`]).
    pub guide: ([u8; 3], bool),
    /// The Image Trace objects drawn with their source image
    /// ([`vectorcraft_render::RenderOptions::trace_source`]).
    pub trace_source: Option<std::sync::Arc<Vec<vectorcraft_doc::NodeId>>>,
    /// The display profile the frame is converted into ([`crate::display_profile::DisplayProfile::key`]),
    /// 0 for none.
    pub display: u64,
    /// The paper under the art that translucent art is blended with before the conversion
    /// ([`crate::display_profile::convert_over`]). None without a display profile, and in Outline.
    pub backdrop: Option<std::sync::Arc<crate::display_profile::Backdrop>>,
    /// The active color settings ([`vectorcraft_color::cms::active_settings`]), the working color
    /// settings ([`vectorcraft_color::cms::working_settings`]) and the loaded profiles' generation
    /// ([`vectorcraft_color::cms::profiles_generation`]) the frame's colors were converted with:
    /// Edit › Color Settings, a profile loaded again under its name or removed, and the front
    /// document's assigned profiles change them without changing the document. A proof of the
    /// working CMYK space converts through the working settings, which can change while the active
    /// settings stay the same.
    pub color: (vectorcraft_color::cms::ColorSettings, vectorcraft_color::cms::ColorSettings, u64),
}

impl CacheKey {
    /// [`Self::backdrop`] with the zoom its grid's cells are measured at, as
    /// [`crate::display_profile::convert_over`] takes it.
    pub(crate) fn over(&self) -> Option<(&crate::display_profile::Backdrop, f64)> {
        self.backdrop.as_deref().map(|b| (b, self.zoom))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Perf {
    pub frame_ms: f64,
    pub render_ms: f64,
    pub fps: f64,
    /// Time plug-in event handlers took before the frame's UI pass, added to its `frame_ms`.
    pub early_events_ms: f64,
}

/// The parts of a frame around and inside [`Perf::frame_ms`], which `ui.inspect` reports. Every
/// field describes the main window's last finished frame: the next frame's
/// [`crate::app::VectorcraftApp::frame_input`] publishes them together, once every pass of that
/// frame and every end-of-pass hook has run.
#[derive(Clone, Debug, Default)]
pub struct FrameSpans {
    /// Time `frame_input` took before the frame: shortcuts the frame before fired, the menu model
    /// refresh and the runtime's input. `Perf::frame_ms` leaves it out.
    pub input_ms: f64,
    /// How many times `frame_input` has run.
    pub input_runs: u64,
    /// Time the panel area (`panel_docking::show`: the docked and floating panels and the canvas
    /// group) took in the frame's last pass.
    pub dock_ms: f64,
    /// Time the document canvases took in the frame's last pass, tiled panes included, with each
    /// floating document window that pass drew counted by its own last pass.
    pub canvas_ms: f64,
    /// The main window's UI passes in the frame, discarded passes included.
    pub passes: usize,
    /// Time the main window's UI callback took over every pass of the frame (input handling,
    /// layout and the plug-in event handlers after the pass), discarded passes included.
    pub passes_ms: f64,
    /// Every request the main window's UI callback made in the frame to discard a pass
    /// (`file:line reason`), a request egui's pass limit denied included; empty when there was
    /// none. A rerun that an end-of-pass hook asks for counts in `passes` and is not listed.
    pub discard_reasons: Vec<String>,
    /// Whether the frame's last pass built an AccessKit tree.
    pub accesskit: bool,
    /// The frame running now, published by the next `frame_input`.
    pub(crate) next_input_ms: f64,
    pub(crate) next_passes: usize,
    pub(crate) next_passes_ms: f64,
    pub(crate) next_discard_reasons: Vec<String>,
    pub(crate) next_dock_ms: f64,
    pub(crate) next_accesskit: bool,
    /// Each window's canvas time in its latest pass, by the pass's number.
    pub(crate) next_canvas: HashMap<egui::ViewportId, (u64, f64)>,
}

impl FrameSpans {
    /// Adds `ms` of canvas time in `viewport`'s pass `pass_nr`. A later pass of the same window,
    /// a rerun of a discarded pass, replaces the earlier one's time.
    pub(crate) fn add_canvas(&mut self, viewport: egui::ViewportId, pass_nr: u64, ms: f64) {
        let entry = self.next_canvas.entry(viewport).or_insert((pass_nr, 0.0));
        if entry.0 != pass_nr {
            *entry = (pass_nr, 0.0);
        }
        entry.1 += ms;
    }

    /// Publishes the frame that has finished, when it ran any pass.
    pub(crate) fn publish(&mut self) {
        if self.next_passes == 0 {
            return;
        }
        self.input_ms = self.next_input_ms;
        self.passes = std::mem::take(&mut self.next_passes);
        self.passes_ms = std::mem::take(&mut self.next_passes_ms);
        self.discard_reasons = std::mem::take(&mut self.next_discard_reasons);
        self.dock_ms = self.next_dock_ms;
        self.accesskit = self.next_accesskit;
        self.canvas_ms = self.next_canvas.drain().map(|(_, (_, ms))| ms).sum();
    }
}
