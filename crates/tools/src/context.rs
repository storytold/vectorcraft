use craft_geom::Rect;

use super::{Document, NodeId, Paint, Point, Selection, Unit, Vec2, distort, guides, select, xform};

/// Which objects a Selection-tool marquee reaches before E reverses its rule for this drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarqueeMode {
    #[default]
    Touching,
    Enclosed,
    /// Screen-right takes enclosed objects; screen-left takes touched objects.
    Directional,
}

/// Paint defaults for new art (the fill/stroke proxy) and the rest of the new-art template.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintDefaults {
    pub fill: Paint,
    pub stroke: Paint,
    /// The shape that the swatches chosen as `fill` and `stroke` give their gradients, and whether
    /// they are pattern swatches ([`PaintDefaults::swatch_place`]).
    pub places: super::SwatchPlaces,
    pub stroke_width: f64,
    /// The appearance new art takes (stroke options, more fills and strokes, effects), its top
    /// fill and stroke repainted with `fill`, `stroke` and `stroke_width`; `None`: one plain fill
    /// and stroke. Its placed gradients are relative to the unit box.
    pub appearance: Option<vectorcraft_doc::Appearance>,
    /// New art's opacity and blend mode.
    pub opacity: f32,
    pub blend: vectorcraft_color::BlendMode,
    /// The graphic style the template came from (by name): new art is linked to it.
    pub style: Option<String>,
    /// The document `style` is in (its session id): new art in another document is not linked.
    pub style_doc: Option<u64>,
    /// The template is the last selection's appearance (New Art Has Basic Appearance off): with
    /// the option on again, new art takes nothing from it ([`PaintDefaults::template`]).
    pub inherited: bool,
    /// The patterns taken out of these paints while the document in front lacks them
    /// ([`PaintDefaults::settle_patterns`]), and whether the fill and stroke are untouched defaults
    /// ([`PaintDefaults::follow_color_mode`]); every value equals every other.
    pub patterns: super::KeptPatterns,
}

impl Default for PaintDefaults {
    /// White fill, 1 pt black stroke, nothing else, in RGB ([`PaintDefaults::for_mode`]).
    fn default() -> Self {
        Self::for_mode(vectorcraft_doc::ColorMode::Rgb)
    }
}

impl PaintDefaults {
    /// The template as new art takes it now: with New Art Has Basic Appearance on (`basic`), one
    /// inherited from a selection gives new art nothing, so it gets one plain fill and stroke.
    pub fn template(&self, basic: bool) -> Option<&vectorcraft_doc::Appearance> {
        self.appearance.as_ref().filter(|_| !(basic && self.inherited))
    }
}

/// The document window on screen, in document coordinates: widgets that stay put on screen (the
/// Plane Switching Widget) are placed with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenFrame {
    /// The window's top-left corner.
    pub origin: Point,
    /// One screen pixel to the right and one down.
    pub right: Vec2,
    pub down: Vec2,
    /// The window's size in screen pixels.
    pub size: (f64, f64),
    /// The widths of the strips the window's scroll bars take along its right and bottom edges, in
    /// screen pixels (zero without scroll bars).
    pub bars: (f64, f64),
}

impl ScreenFrame {
    /// The window's size in screen pixels without the scroll bars' strips.
    pub fn clear_size(&self) -> (f64, f64) {
        ((self.size.0 - self.bars.0).max(0.0), (self.size.1 - self.bars.1).max(0.0))
    }

    /// The document point `x`, `y` screen pixels from the window's top-left corner.
    pub fn at(&self, x: f64, y: f64) -> Point {
        self.origin + self.right * x + self.down * y
    }
    /// Where the document point `p` is, in screen pixels from the window's top-left corner (the
    /// inverse of [`Self::at`]); none for a degenerate frame.
    pub fn to_screen(&self, p: Point) -> Option<(f64, f64)> {
        let (r, d, v) = (self.right, self.down, p - self.origin);
        let det = r.x * d.y - d.x * r.y;
        (det.is_finite() && det.abs() > 1e-12).then_some(((v.x * d.y - d.x * v.y) / det, (r.x * v.y - v.x * r.y) / det))
    }
}

/// The Character panel's Snap to Glyph options (`view.snapToGlyph.options`): which guides View ›
/// Snap to Glyph gives. All on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GlyphSnap {
    /// The baseline of a single line of type.
    pub baseline: bool,
    /// The x-height: the top of its lowercase letters.
    pub x_height: bool,
    /// Glyph Bounds: each glyph's top, bottom, left and right edges.
    pub bounds: bool,
    /// Proximity Guides: across the baseline at both edges of each character's width.
    pub proximity: bool,
    /// Angular Guides: along a glyph's slanted straight segments, and every guide of rotated type
    /// (which runs at its angle).
    pub angular: bool,
    /// Anchor Point: the anchor points of each glyph's outline.
    pub anchors: bool,
}

impl Default for GlyphSnap {
    fn default() -> Self {
        Self { baseline: true, x_height: true, bounds: true, proximity: true, angular: true, anchors: true }
    }
}

impl GlyphSnap {
    /// These options with the ones `p` names (camelCase booleans), or why `p` can't set them.
    pub fn merged(self, p: &serde_json::Value) -> Result<Self, String> {
        let mut o = serde_json::to_value(self).map_err(|e| e.to_string())?;
        match (p, o.as_object_mut()) {
            (serde_json::Value::Null, _) => {}
            (serde_json::Value::Object(given), Some(cur)) => {
                for (k, v) in given {
                    let slot = cur.get_mut(k).ok_or_else(|| format!("unknown Snap to Glyph option `{k}`"))?;
                    *slot = serde_json::Value::Bool(v.as_bool().ok_or_else(|| format!("`{k}` must be true or false"))?);
                }
            }
            _ => return Err("the Snap to Glyph options must be an object".into()),
        }
        serde_json::from_value(o).map_err(|e| e.to_string())
    }
}

/// The Pixel Snapping Options (`view.snapToPixel.options`): which edits View › Snap to Pixel lands
/// on whole pixels. All on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PixelSnap {
    /// While Drawing: points placed by the drawing tools, ruler origins and measurements.
    pub drawing: bool,
    /// While Moving: the selection, its anchors and segments, artboards and ruler guides moved.
    pub moving: bool,
    /// While Scaling: the edges a bounding-box, Free Transform, Scale tool, artboard or slice
    /// handle drags.
    pub scaling: bool,
}

impl Default for PixelSnap {
    fn default() -> Self {
        Self { drawing: true, moving: true, scaling: true }
    }
}

impl PixelSnap {
    /// These options with the ones `p` names (booleans), or why `p` can't set them.
    pub fn merged(self, p: &serde_json::Value) -> Result<Self, String> {
        let mut o = serde_json::to_value(self).map_err(|e| e.to_string())?;
        match (p, o.as_object_mut()) {
            (serde_json::Value::Null, _) => {}
            (serde_json::Value::Object(given), Some(cur)) => {
                for (k, v) in given {
                    let slot = cur.get_mut(k).ok_or_else(|| format!("unknown Pixel Snapping option `{k}`"))?;
                    *slot = serde_json::Value::Bool(v.as_bool().ok_or_else(|| format!("`{k}` must be true or false"))?);
                }
            }
            _ => return Err("the Pixel Snapping options must be an object".into()),
        }
        serde_json::from_value(o).map_err(|e| e.to_string())
    }
}

/// The kind of edit a snap serves, which picks the Pixel Snapping option that applies to it
/// ([`ToolContext::snaps_to_pixel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelOp {
    Drawing,
    Moving,
    Scaling,
}

/// The isolated group, layer or object in isolation mode, of `isolation` (the document's isolated
/// node). Pattern editing mode, opacity mask editing and symbol editing mode isolate their own
/// layer, which does not count here; an object isolated inside them counts.
pub fn ordinary_isolation(doc: &Document, isolation: Option<NodeId>) -> Option<NodeId> {
    isolation.filter(|l| {
        !doc.pattern_edit.as_ref().is_some_and(|e| e.layer == *l)
            && !doc.mask_edit.as_ref().is_some_and(|e| e.layer == *l)
            && !doc.symbol_edit.as_ref().is_some_and(|e| e.layer == *l)
    })
}

/// Whether `id` is the object isolated by `isolation` (the document's isolated node) or inside it.
/// Always true outside isolation mode. The editing layers of pattern, opacity mask and symbol
/// editing count as isolated objects here.
pub fn in_isolation(doc: &Document, isolation: Option<NodeId>, id: NodeId) -> bool {
    isolation.is_none_or(|iso| doc.ancestry(id).is_some_and(|a| a.contains(&iso)))
}

/// The side (screen points) of the theme's standard handle, `size.handle.md`, that
/// [`ToolContext::theme_handle_side`] holds when no window has read the theme (headless).
pub const DEFAULT_THEME_HANDLE_SIDE: f64 = 8.0;

/// The least side (screen points) of a bounding-box handle, however small the theme's handle and
/// Selection & Anchor Display › Size make it: VectorCraft's own limit.
const MIN_BOX_HANDLE_SIDE: f64 = 1.0;

/// Points added to (or subtracted from) the default mark size at `anchor_size` (Selection & Anchor
/// Display › Size, 1 to 7; default 3): steps down by 1.5 pt per step below Size 3 (`-3.0` at
/// Size 1, `-1.5` at Size 2) and up by 1.0 pt per step above (`+1.0`..`+4.0`).
pub fn anchor_size_delta(anchor_size: u32) -> f64 {
    let step = f64::from(anchor_size.clamp(1, 7)) - 3.0;
    if step < 0.0 { step * 1.5 } else { step }
}

/// The side (screen points) the canvas draws the selection's bounding-box handles at:
/// `theme_side` (the theme's `size.handle.md`) at the default Selection & Anchor Display › Size 3,
/// stepped by [`anchor_size_delta`] for `anchor_size` (1 to 7) as the anchors grow, and never less
/// than 1 point. A `theme_side` that is not a positive finite number counts as
/// [`DEFAULT_THEME_HANDLE_SIDE`], as the canvas's handles fall back to the theme's own side.
pub fn box_handle_side(theme_side: f64, anchor_size: u32) -> f64 {
    let theme_side = if theme_side.is_finite() && theme_side > 0.0 { theme_side } else { DEFAULT_THEME_HANDLE_SIDE };
    (theme_side + anchor_size_delta(anchor_size)).max(MIN_BOX_HANDLE_SIDE)
}

/// Evenly spaced ruler ticks, in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerTicks {
    /// The point both rulers count from.
    pub zero: Point,
    /// The distance between neighboring ticks along x and along y.
    pub spacing: Vec2,
}

impl RulerTicks {
    /// `v` (an x with `along_x`, else a y) on the nearest tick; `v` itself where the spacing is unusable.
    pub fn snap(&self, along_x: bool, v: f64) -> f64 {
        let (zero, spacing) = if along_x { (self.zero.x, self.spacing.x) } else { (self.zero.y, self.spacing.y) };
        if spacing.is_finite() && spacing > 0.0 { zero + ((v - zero) / spacing).round() * spacing } else { v }
    }
}

/// Read-only context a tool sees.
pub struct ToolContext<'a> {
    pub doc: &'a Document,
    /// The rulers' zero point with the view's active artboard (see
    /// [`Document::ruler_origin_for`]): where ruler ticks and measured positions count from.
    pub ruler_origin: Point,
    /// The ticks the rulers show when they do not count `unit` from `ruler_origin` (video rulers).
    pub ruler_ticks: Option<RulerTicks>,
    /// Which open document `doc` is (its process-unique id) and its revision, which moves with
    /// every change of the document or the selection: what a tool keeps between pointer events
    /// for the document as it is (the snap targets of hovering) is keyed on it.
    pub revision: (u64, u64),
    /// The newest step in the current undo history, even when `doc` is an older snapshot on
    /// screen. The number is unique to the step and survives Undo and Redo. It is 0 with no step.
    pub undo_step: u64,
    /// Whether Undo took back the step with this number (see [`Self::undo_step`]). A step that the
    /// history no longer keeps but that is still in effect was not undone.
    pub step_undone: Option<&'a dyn Fn(u64) -> bool>,
    /// The document is still the snapshot of an unapplied typing preview. The Type tool's
    /// pending runs are current text, rather than an edit from outside the tool.
    pub deferred_text_preview: bool,
    pub selection: &'a Selection,
    /// Works out the selection [`crate::Action::Cancel`] brings back: the one the open interaction
    /// began with, without the guides and slices locked or hidden since. None while none is open.
    pub cancel_selection: Option<&'a dyn Fn() -> Selection>,
    /// The bounds Fit to Selected Art fits an artboard to for one object, with its brush art and
    /// effects: what a click of the Artboard tool on it fits. Without it the tool goes by the
    /// object's visual bounds.
    pub fit_bounds: Option<&'a dyn Fn(NodeId) -> Option<Rect>>,
    /// Screen pixels per document point.
    pub zoom: f64,
    /// Selection-tool marquee rule; other selection tools keep their own rules.
    pub marquee_mode: MarqueeMode,
    pub isolation: Option<NodeId>,
    pub paint: &'a PaintDefaults,
    /// New Art Has Basic Appearance is on ([`PaintDefaults::template`]).
    pub new_art_basic: bool,
    pub outline: bool,
    /// View → Show Artboards: the canvas draws the artboard backgrounds.
    pub show_artboards: bool,
    /// The transparency grid replaces the artboard paper outside Outline view.
    pub show_transparency_grid: bool,
    /// View Opacity Mask: the canvas shows only the edited opacity mask, in grayscale.
    pub mask_view: bool,
    pub smart_guides: bool,
    /// A marked width and height used by selection resize snapping.
    pub snap_size_reference: Option<[f64; 2]>,
    /// Smart Guides › Snap to Slices while the slices are shown (View → Show Slices): with Smart
    /// Guides on, the edges and centers of the user slices are snap targets too.
    pub snap_to_slices: bool,
    /// View → Show Guides with Lock Guides off: the tools pick and drag ruler guides and guide paths.
    /// Whether a guide can be a snap target depends on [`Self::guides_visible`].
    pub guides_pickable: bool,
    /// View → Show Guides: ruler guides and guide paths are drawn. The ones shown, locked or not, can be
    /// snap targets when the snapping options allow it.
    pub guides_visible: bool,
    /// The Allow Snapping preference. When off, the session clears `smart_guides`, `snap_to_grid`, `snap_to_pixel` and `snap_to_point`.
    /// The slice tools read this field for their own ruler-guide pass.
    pub allow_snapping: bool,
    /// View → Hide Template: omit template layers when checking what covers an anchor, and from what
    /// a transform tool's reference point snaps to.
    pub hide_templates: bool,
    pub snap_to_grid: bool,
    /// Always land on a gridline when Snap to Grid is on, regardless of its distance.
    pub force_snap_to_grid: bool,
    /// Allow guides and artwork to snap before falling back to the grid.
    pub prefer_snap_targets_over_grid: bool,
    /// Bounding box shown (View → Show/Hide Bounding Box).
    pub show_bbox: bool,
    /// View → Snap to Pixel. Which edits it snaps is [`Self::pixel_snap`]'s choice
    /// ([`Self::snaps_to_pixel`]).
    pub snap_to_pixel: bool,
    /// The Pixel Snapping Options: whether Snap to Pixel snaps drawing, moving and scaling.
    pub pixel_snap: PixelSnap,
    /// View → Snap to Point: with Smart Guides off, dragged selections, drawn points and picked
    /// points (a transform's reference point) land on anchors and ruler guides within
    /// [`Self::snap_tolerance`].
    pub snap_to_point: bool,
    /// View → Snapping → Snap to Tangent: with Smart Guides on, a line drawn
    /// from an anchor lands where it touches a nearby curve, and a Line Segment
    /// drag from one convex curved path to another lands on their common tangent.
    pub snap_tangent: bool,
    /// View → Snapping → Snap to Perpendicular: with Smart Guides on, a line drawn from an anchor
    /// lands where it meets a nearby segment square.
    pub snap_perpendicular: bool,
    /// View → Snap to Glyph: drawn points snap to live-text glyph bounds, and on a single line of type
    /// to its baseline, x-height, character widths and glyph anchor points (with Smart Guides).
    pub snap_to_glyph: bool,
    /// Which of Snap to Glyph's guides there are (the Character panel's Snap to Glyph options).
    pub glyph_snap: GlyphSnap,
    /// View → Show Corner Widget: paths show draggable Live Corners widgets in their corners.
    pub corner_widgets: bool,
    /// View → Show Edges: the Shared Points tool marks the edges under the pointer and the selected ones.
    pub edges: bool,
    /// The Control bar's Show Shape Widgets: selected live shapes show their corner, pie and side
    /// widgets to the Selection tool and the shape tools. Direct Selection's corner widgets follow
    /// [`Self::corner_widgets`] alone.
    pub shape_widgets: bool,
    /// General › Repeat › Show a Center Handle on Radial Repeats shows a handle at the center of a
    /// selected radial repeat's circle when the radius is above 0. Dragging it moves the center
    /// while keeping the instance count and radius the same ([`crate::repeat_radial`]).
    pub radial_repeat_center: bool,
    /// Which paint proxy is in front (true = Fill): the one the Gradient tool edits.
    pub fill_active: bool,
    /// The selected gradient stop (`gradient.selectStop`), marked on the gradient annotator. For
    /// an Eyedropper pick armed for a stop of the gradient a tool paints with, only a stop still
    /// selected on that gradient.
    pub gradient_stop: Option<usize>,
    /// Is [`Self::paint`]'s paint behind the proxy in front ([`Self::fill_active`]) the color the
    /// active tool, or the tool an armed one-shot pick returns to, paints with (the Live Paint
    /// Bucket's fill and stroke, the Shape Builder's fill), or was the pick armed for a stop of
    /// that tool's paint? A pick armed for such a stop then ends once [`Self::gradient_stop`] no
    /// longer names it, also after the stop was cleared or the other proxy came to the front.
    pub tool_paints: bool,
    /// The Appearance panel's active fill/stroke (paint-order index into the first selected
    /// object's stack); paint tools show and edit that item.
    pub appearance_item: Option<usize>,
    /// General → Constrain Angle (degrees): Shift constrains drags to 45° steps from it.
    pub constrain_angle: f64,
    /// General → Keyboard Increment: arrow-key nudges in document units (Shift multiplies by 10).
    pub keyboard_increment: f64,
    /// The selected freeform gradient point (`paint.freeform.selectPoint`), marked on the
    /// freeform annotator.
    pub freeform_point: Option<usize>,
    /// The paint the selected freeform point was selected on: its index, document uid, paint
    /// owner, paint row and Fill/Stroke (`stroke`), also after another proxy, row or object has
    /// focus now. None when no freeform point is selected.
    pub freeform_point_mark: Option<(usize, u64, NodeId, Option<usize>, bool)>,
    /// `freeform_point` was added to several gradients at once, where its index can differ: a point command without
    /// `index` edits it in each of them.
    pub freeform_point_added: bool,
    /// The preview on show removed the selected freeform point, and no command has set the selection since: the next
    /// preview selects that point again.
    pub freeform_point_removed: bool,
    /// Eyedropper Options' raster sample size: the pixels square averaged when the Eyedropper
    /// samples an image (1, 3 or 5).
    pub raster_sample: u32,
    /// General → Use Preview Bounds: the bounding box measures visual bounds (strokes included).
    pub preview_bounds: bool,
    /// The Control bar's Transform Each switch: with a key object set, a drag of the Selection
    /// tool's bounding box or with a transform tool measures by the key object and transforms each
    /// selected object about its own center.
    pub transform_key_object_each: bool,
    /// General → Scale Strokes & Effects: a scale scales the strokes and effects with the art.
    pub scale_strokes: bool,
    /// General → Scale Symbol Art Strokes: with [`Self::scale_strokes`], a scale of a symbol
    /// instance scales the strokes in its art too.
    pub scale_symbol_art_strokes: bool,
    /// Type › Measure Type by Glyph Bounds: the bounding box measures each point type object
    /// selected as an object (not inside a selected group) by the ink of its glyphs
    /// ([`vectorcraft_effects::preview::Measure`]).
    pub glyph_bounds: bool,
    /// General → Keep Bounding Box Square to the Page: the bounding box, its handles and the axes
    /// of the tools that follow it are square to the page, also for objects that keep an angle
    /// after a rotation ([`vectorcraft_doc::Node::bbox_angle`]).
    pub square_box: bool,
    /// The selection box measured from the pending preview for the tool's overlays.
    pub deferred_box: Option<vectorcraft_doc::OrientedBox>,
    /// The session's memo of the selection tools' measurements for the document as it is
    /// ([`select::PreviewMemo`]); without one they measure on every call.
    pub preview_memo: Option<&'a select::PreviewMemo>,
    /// Units ▸ General: the unit measurement labels show lengths in.
    pub unit: Unit,
    /// Units ▸ Stroke: the unit measurement labels show stroke widths in.
    pub stroke_unit: Unit,
    /// Clipboard Handling → When pasting text: Keep Plain Text. Text pasted while typing takes
    /// the style at the caret, even the text the Type tool copied with its formatting.
    pub paste_plain_text: bool,
    /// The text given to [`crate::Tool::text_input`] was typed on the keyboard (a key or an IME
    /// commit), not inserted from the Glyphs panel or a paste: a lone typed `”` may then take the
    /// document's opening quote ([`vectorcraft_doc::Quotes::typed_as_straight`]), a letter may make
    /// the closing quote before it an apostrophe, and text the Type tool copied is typed without its
    /// formatting.
    pub typed_from_keyboard: bool,
    /// Units ▸ Numbers Without Units Are Points: a bare number typed for a length in picas counts
    /// points ([`Self::bare_unit`]).
    pub bare_numbers_are_points: bool,
    /// View → Hide Slices: the Slice Selection tool can't pick hidden slices.
    pub slices_hidden: bool,
    /// View → Lock Slices: the Slice Selection tool leaves locked slices alone.
    pub slices_locked: bool,
    /// General → Disable Auto Add/Delete is off: the Pen adds an anchor on a selected path's
    /// segment and deletes one of its anchors.
    pub auto_add_delete: bool,
    /// Ease Arc Ends Toward the Chord, the preference `shape.arc` draws with
    /// ([`crate::draw2::ease_arc_ends`]).
    pub ease_arc_ends: bool,
    /// Selection & Anchor Display → Select Newly Drawn Objects: off, the Pen, the Curvature tool
    /// and the type tools select again what was selected before a new path or type object once it
    /// is finished.
    pub select_new_art: bool,
    /// Selection & Anchor Display → Select Paths Edited with Width Tool (off by default): on,
    /// modifying an unselected path's variable-width stroke with the Width tool selects it.
    pub select_width_edited_paths: bool,
    /// Control bar with the Width tool → Start Arrow (off by default): on, the
    /// Width tool shows a triangle beside each closed subpath of a selected or hovered stroke with a
    /// width profile, which drags where the profile starts.
    pub width_start_arrow: bool,
    /// Selection & Anchor Display → Tolerance: how near (screen pixels) a click must be to a path
    /// or an anchor to pick it.
    pub selection_tolerance: f64,
    /// Selection & Anchor Display → Size (1–7, default 3): how big anchors and handles are drawn.
    pub anchor_size: u32,
    /// The theme's standard handle side (screen points, `size.handle.md`) the canvas draws the
    /// bounding box's handles from: [`Self::box_handle_side`].
    pub theme_handle_side: f64,
    /// Selection & Anchor Display → Object Selection by Path Only: a click inside a filled path
    /// doesn't pick it, only one on its path does.
    pub path_only: bool,
    /// Selection hits blends and envelopes on their evaluated artwork.
    pub painted_live_art_only: bool,
    /// Selection & Anchor Display → Select Inside Unfilled Shapes (off by default): a selection
    /// tool click inside a closed path with no fill picks it where nothing else is hit, instead of
    /// starting a marquee.
    pub unfilled_interiors: bool,
    /// Type → Type Object Selection by Path Only: type is picked on its type path only (point
    /// type's baseline, area type's frame, type on a path's path), not anywhere in its bounds.
    pub type_path_only: bool,
    /// General → Double Click To Isolate: a double-click on a group with the Selection tool
    /// isolates it.
    pub double_click_isolate: bool,
    /// General → Double-Click Adds Anchor Points: a plain double-click on a path segment with Direct
    /// Selection adds an anchor there.
    pub double_click_adds_anchor: bool,
    /// Paintbrush Tool Options → Paintbrush Click Draws a Dot: a Paintbrush click that does not drag, with no named
    /// brush, draws a dot at the click (`path.freehand` with `dot: true`).
    pub paintbrush_click_dot: bool,
    /// Selection & Anchor Display → Command Click to Select Objects Behind: once a Cmd/Ctrl press
    /// with the Selection tool has armed it ([`Self::behind_armed`]), a Cmd/Ctrl-click selects the
    /// object under the selected one, the next click the one under that.
    pub select_behind: bool,
    /// A Cmd/Ctrl press with the Selection tool came before, and Cmd/Ctrl has been held since: the
    /// next Cmd/Ctrl-click over the selection selects behind ([`Self::select_behind`]). The first
    /// press is lent to Direct Selection or Group Selection.
    pub behind_armed: bool,
    /// Selection & Anchor Display → Highlight anchors on mouse over: Direct Selection marks the
    /// anchor under the pointer.
    pub highlight_anchors: bool,
    /// Selection & Anchor Display → Highlight Nearest Scissors Cut Point: while hovering with
    /// the Scissors tool, the nearest point a click could cut is highlighted even while the
    /// pointer is not on it.
    pub highlight_nearest_scissors_cut: bool,
    /// Selection & Anchor Display → Snap to Point (screen pixels): how near an anchor or a ruler
    /// guide pulls the pointer while View → Snap to Point is on.
    pub snap_tolerance: f64,
    /// Selection & Anchor Display → Show handles when multiple anchors are selected: off, Direct
    /// Selection shows and drags the handles of selected segments, and an anchor's only while no
    /// other point is selected.
    pub handles_multiple: bool,
    /// Selection & Anchor Display → Cmd/Ctrl-Drag Scales Both Handles in Proportion (off by
    /// default): on, a Direct Selection Cmd/Ctrl-drag of a direction handle scales both of its
    /// anchor's handles by one factor, each on its own line, instead of mirroring the opposite one.
    pub cmd_drag_scales_handles: bool,
    /// Selection & Anchor Display → Arrow Keys Move Selected Handles (off by default): on, the
    /// arrow keys nudge the direction handles picked with Direct Selection or Shared Points.
    pub arrow_keys_move_handles: bool,
    /// Selection & Anchor Display → Alt-Drag Keeps the Copy When Alt Is Released First (off by
    /// default): on, a drag that has shown a copy goes on copying once Alt is let go
    /// ([`Self::drag_copies`]).
    pub alt_drag_keeps_copy: bool,
    /// The drag in progress has shown a copy to keep. It has shown none while each preview that asked for
    /// one failed (a perspective move whose pointer is past the plane's horizon, for one), made no copy,
    /// or came in the batch of samples being handled now.
    pub copy_shown: bool,
    /// Selection & Anchor Display → Draw the Reflect Axis with One Drag (off by default): on, a drag
    /// with the Reflect tool draws the axis from the point it starts on, not from the reference point.
    pub reflect_drag_draws_axis: bool,
    /// Selection & Anchor Display → Hide Corner Widget for angles greater than (degrees): corners
    /// wider than this show no Live Corners widget.
    pub corner_widget_max_angle: f64,
    /// Selection & Anchor Display → Move Locked and Hidden Artwork with Artboard.
    pub move_locked_with_artboard: bool,
    /// Selection & Anchor Display → Enable Rubber Band for Pen Tool: the Pen previews the next
    /// segment to the pointer.
    pub pen_rubber_band: bool,
    /// Selection & Anchor Display → Enable Rubber Band for Curvature Tool.
    pub curvature_rubber_band: bool,
    /// Type → Fill New Type Objects With Placeholder Text: type the Type tools place starts with
    /// placeholder text, selected.
    pub placeholder_text: bool,
    /// The character settings chosen with no type selected (`text.newTypeStyle`), which the type the
    /// Type tools place starts with: the `attrs` of `text.create`. `None` when none is chosen.
    pub new_type_attrs: Option<&'a serde_json::Map<String, serde_json::Value>>,
    /// Type → Start Lists From Typed Markers: a list marker and a space typed at the start of a
    /// paragraph start a list ([`crate::text::TypeTool`]).
    pub typed_lists: bool,
    /// Smart Guides → Color: the smart guides' lines and labels (RGB).
    pub smart_guide_color: [u8; 3],
    /// Smart Guides → Alignment Guides: the lines along the edges and centres the art lines up
    /// with show. Off, the art still snaps into line.
    pub alignment_guides: bool,
    /// Smart Guides → Anchor/Path Labels: the "anchor", "center", "midpoint", "path"… labels show.
    pub anchor_path_labels: bool,
    /// Smart Guides → Measurement Labels: the size and offset readouts while drawing and moving.
    pub measurement_labels: bool,
    /// Measure & Inspect Tool Options → Curve Normal Divisions: the equal steps of a segment that Shift shows normals at.
    pub measure_curve_normal_divisions: u32,
    /// Smart Guides → Transform Tools: the readouts while scaling, rotating and shearing.
    pub transform_tools_guides: bool,
    /// Smart Guides → Spacing Guides: a moved selection snaps to spacing equal to the gap between
    /// two other objects in its row or column, or evenly between its two neighbours, and the
    /// equal gaps show.
    pub spacing_guides: bool,
    /// Whether the drawing gesture can snap to equal spacing.
    pub drawing_spacing_guides: bool,
    /// Smart Guides → Invoke Distance Guides: with the Selection tool, Alt/Option held over another
    /// object shows how far the selection is from it, and over an empty part of an artboard how
    /// far it is from the artboard's edges ([`guides::distance_guides`]).
    pub distance_guides: bool,
    /// Smart Guides → Angle Ticks While Rotating: with Smart Guides on, a rotation drag (the
    /// bounding box, the Rotate tool, Free Transform) shows angle ticks around its pivot and
    /// snaps its turn to one within Snapping Tolerance ([`guides::ticks::rotation_ticks`]).
    pub rotation_angle_ticks: bool,
    /// Smart Guides → Ctrl Locks the Rotation Line to an Axis: with Smart Guides on and this on,
    /// holding Ctrl with the Rotate tool locks the line from the reference point to the pointer to
    /// the nearest horizontal or vertical direction.
    pub rotation_ctrl_axis_lock: bool,
    /// Smart Guides → Angle Tick Step: the degrees from one tick of [`Self::rotation_angle_ticks`] to
    /// the next, in [`crate::rotation_step::RANGE`].
    pub rotation_tick_step: f64,
    /// Smart Guides → Shift Step While Rotating: the degrees of one step of a rotation drag with
    /// Shift held, in [`crate::rotation_step::RANGE`]. It applies with Smart Guides off too.
    pub rotation_shift_step: f64,
    /// Smart Guides → Level Guides While Rotating: with Smart Guides on, a rotation drag of art (the
    /// bounding box, the Rotate tool, Free Transform) snaps its turn to one that lines two of the
    /// selection's anchors up horizontally or vertically, within Snapping Tolerance, and shows a
    /// line through them ([`guides::level::LevelSnap`]).
    pub rotation_level_guides: bool,
    /// Smart Guides → Snap to Last Location: a selection moved by dragging goes back to where the
    /// move began while it is within Snapping Tolerance of it ([`guides::Targets::snap_back`]).
    pub snap_to_last_location: bool,
    /// Smart Guides → Snap Moved Objects by Nearest Point: a selection dragged from inside its art
    /// lands its nearest anchor or edge on the other art's paths
    /// ([`guides::Targets::snap_moved_art`]).
    pub snap_moved_nearest: bool,
    /// Smart Guides → Snap Moved Objects Tangent to Paths: with [`Self::snap_tangent`], the outline of
    /// a dragged selection lands tangent to the other art's paths, wherever it was grabbed
    /// ([`guides::Targets::snap_moved_art`]).
    pub snap_moved_tangent: bool,
    /// Smart Guides → Snapping Scope: the art whose anchors, edges, centres, gaps and glyphs give
    /// snap targets ([`Self::snap_art`]); the whole document by default.
    pub snap_scope: guides::SnapScope,
    /// Smart Guides → Snapping Tolerance (screen pixels): how near a smart guide target pulls the
    /// pointer, a dragged edge or a drawn point.
    pub snapping_tolerance: f64,
    /// Smart Guides → Construction Guides: the angles (degrees, counter-clockwise from the x axis
    /// as seen on the page) of the lines through the point a drawn point leaves from, onto which a
    /// point near one lands ([`guides::construction_angles`]); none with the option off.
    pub construction_angles: &'static [f64],
    /// Smart Guides → Angle Ticks for Type on a Path: with Smart Guides on, dragging a bracket of
    /// type on a circle or an ellipse shows angle ticks around it and snaps the bracket to them
    /// ([`crate::pathtype::BracketDrag`]). Off by default.
    pub type_path_angle_ticks: bool,
    /// The document window (none headless): screen-fixed widgets sit in it.
    pub screen: Option<ScreenFrame>,
    /// Where the Plane Switching Widget sits (Perspective Grid Options); None while it's hidden.
    pub plane_widget: Option<distort::perspective::widget::WidgetCorner>,
    /// What Automatic Plane Positioning takes a point from (Perspective Grid Options).
    pub plane_targets: distort::perspective::widget::PlaneTargets,
    /// The objects of the Global Edit in progress (Select › Start Global Edit), the one it started
    /// from first, each with its transform; empty while Global Edit is off.
    pub global_edit: &'a [(NodeId, craft_geom::Affine)],
    /// While an interaction is in progress: the document as it was when the interaction began,
    /// which each preview of the interaction replaces the document with before it applies. None
    /// outside an interaction.
    pub interaction_doc: Option<&'a Document>,
    /// While an interaction is in progress: the selection its previews start from, without the objects
    /// that a command run during it removed, hid or locked, and the document revision
    /// ([`Self::revision`]) at which it began or such a command last changed [`Self::interaction_doc`].
    pub interaction_base: Option<(&'a Selection, u64)>,
}

impl<'a> ToolContext<'a> {
    /// The art snap targets are gathered from: the document, limited as Smart Guides › Snapping
    /// Scope asks ([`Self::snap_scope`]), with the art its clipping masks show in the current view.
    pub fn snap_art(&self) -> guides::SnapArt<'a> {
        guides::SnapArt { doc: self.doc, scope: self.snap_scope, masks: self.hit_options() }
    }
}

impl ToolContext<'_> {
    /// The step (degrees) a rotation drag turns in: [`Self::rotation_shift_step`] with `shift`,
    /// Shift held, else none.
    pub fn shift_turn(&self, shift: bool) -> Option<f64> {
        shift.then_some(self.rotation_shift_step)
    }
    /// Whether a drag that copies while Alt is down copies now: `alt`, whether Alt is down;
    /// `copied`, whether the drag's last preview asked for a copy, which
    /// [`Self::alt_drag_keeps_copy`] keeps until the drag ends once one has shown
    /// ([`Self::copy_shown`]).
    pub fn drag_copies(&self, alt: bool, copied: bool) -> bool {
        alt || (copied && self.alt_drag_keeps_copy && self.copy_shown)
    }
    /// How the bounding box measures the selection: [`Self::preview_bounds`] and
    /// [`Self::glyph_bounds`].
    pub fn bounds_measure(&self) -> vectorcraft_effects::preview::Measure {
        vectorcraft_effects::preview::Measure { preview: self.preview_bounds, glyphs: self.glyph_bounds }
    }
    /// The geometric edges of the box [`Self::bounds_measure`] measures, which Smart Guides line up
    /// in a resize and on whole pixels: the same measure without Use Preview Bounds.
    pub(crate) fn edges_measure(&self) -> vectorcraft_effects::preview::Measure {
        vectorcraft_effects::preview::Measure { preview: false, ..self.bounds_measure() }
    }
    /// The side (screen points) of the bounding box's handles as the canvas draws them:
    /// [`box_handle_side`] of [`Self::theme_handle_side`] and [`Self::anchor_size`].
    pub fn box_handle_side(&self) -> f64 {
        box_handle_side(self.theme_handle_side, self.anchor_size)
    }
    /// Tolerance in document units for `px` screen pixels.
    pub fn tol(&self, px: f64) -> f64 {
        px / self.zoom.max(1e-9)
    }
    /// How far the view is turned (Rotate View), in degrees clockwise on screen; 0 without a
    /// window.
    pub fn view_angle(&self) -> f64 {
        // `right` is one screen pixel to the right, in document units.
        self.screen.map(|s| (-s.right.y).atan2(s.right.x).to_degrees()).filter(|a| a.is_finite()).unwrap_or(0.0)
    }
    /// The selected freeform point when it was selected on paint `id` (row `item`, `stroke`),
    /// even after another proxy, row or object has focus now. None while no point is selected on
    /// that paint (or the point was selected on another paint).
    pub fn freeform_point_on(&self, id: NodeId, item: Option<usize>, stroke: bool) -> Option<usize> {
        let (index, doc, mark_id, mark_item, mark_stroke) = self.freeform_point_mark?;
        (doc == self.revision.0 && mark_id == id && mark_item == item && mark_stroke == stroke).then_some(index)
    }
    /// How near (document units) a smart guide target pulls: Smart Guides → Snapping Tolerance.
    pub fn snap_tol(&self) -> f64 {
        self.tol(self.snapping_tolerance)
    }
    /// The unit a length typed without one is in, as in the General length fields: the General unit,
    /// or points for picas with [`Self::bare_numbers_are_points`].
    pub fn bare_unit(&self) -> Unit {
        if self.bare_numbers_are_points && self.unit == Unit::Picas { Unit::Points } else { self.unit }
    }
    /// A position as measurement labels show it: `p` from the rulers' zero point, x then y, in the
    /// General unit (`4.00 mm, -3.20 mm`).
    pub fn position_label(&self, p: Point) -> String {
        let d = p - self.ruler_origin;
        format!("{}, {}", self.len(d.x), self.len(d.y))
    }
    /// A length as measurement labels show it, in the General unit (`12.50 mm`).
    pub fn len(&self, v: f64) -> String {
        self.unit.readout(v)
    }
    /// A size label: `W: …` over `H: …`.
    pub fn size_label(&self, w: f64, h: f64) -> String {
        format!("W: {}\nH: {}", self.len(w), self.len(h))
    }
    /// Star tool drag: outer (R1) and inner (R2) radii from the centre to the pointer.
    pub fn star_radii_label(&self, outer: f64, inner: f64) -> String {
        format!("R1: {}\nR2: {}", self.len(outer), self.len(inner))
    }
    /// The move an arrow key nudges by: General › Keyboard Increment, ten times with Shift and a
    /// tenth with Ctrl/Cmd ([`nudge_step`]), along General › Constrain Angle's axes; `None` for
    /// other keys.
    pub fn arrow_nudge(&self, key: crate::ToolKey, mods: crate::Mods) -> Option<Vec2> {
        use crate::ToolKey;
        let step = nudge_step(self.keyboard_increment, mods.shift, mods.cmd);
        let d = match key {
            ToolKey::Left => Point::new(-step, 0.0),
            ToolKey::Right => Point::new(step, 0.0),
            ToolKey::Up => Point::new(0.0, -step),
            ToolKey::Down => Point::new(0.0, step),
            _ => return None,
        };
        Some(craft_geom::constrain_axes(self.constrain_angle).map_or(d, |axes| axes * d).to_vec2())
    }
    /// A move label: `dX: …` over `dY: …`.
    pub fn offset_label(&self, dx: f64, dy: f64) -> String {
        format!("dX: {}\ndY: {}", self.len(dx), self.len(dy))
    }
    /// A segment label while drawing: distance, angle and offsets between two points.
    pub fn segment_measure_label(&self, a: Point, b: Point) -> String {
        let (dist, ang, dx, dy) = xform::measure(a, b);
        format!("D: {}\nAngle: {ang:.1}°\n{}", self.len(dist), self.offset_label(dx, dy))
    }
    /// Does View › Snap to Pixel land an edit of kind `op` on whole pixels: is it on, with the
    /// Pixel Snapping option for `op` on too?
    pub fn snaps_to_pixel(&self, op: PixelOp) -> bool {
        self.snap_to_pixel
            && match op {
                PixelOp::Drawing => self.pixel_snap.drawing,
                PixelOp::Moving => self.pixel_snap.moving,
                PixelOp::Scaling => self.pixel_snap.scaling,
            }
    }
    /// Whether the grid excludes nearby artwork and Smart Guide targets.
    pub(crate) fn grid_overrides_snap_targets(&self) -> bool {
        self.snap_to_grid && !self.prefer_snap_targets_over_grid
    }
    /// What Snap to Grid snaps to: the grid's subdivisions (or its lines without any).
    pub fn grid_step(&self) -> f64 {
        self.doc.grid.spacing / self.doc.grid.subdivisions.max(1) as f64
    }
    /// The distance a gridline pulls in document units. The forced mode reaches every point in a grid cell.
    pub(crate) fn grid_tolerance(&self) -> f64 {
        if self.force_snap_to_grid { self.grid_step() } else { self.tol(2.0) }
    }
    /// A grid adjustment along one axis.
    pub(crate) fn grid_adjustment(&self, delta: f64) -> f64 {
        if self.force_snap_to_grid || delta.abs() <= self.grid_tolerance() { delta } else { 0.0 }
    }
    /// Choose a reachable gridline by its axis distance, then travel along unit direction `u`.
    pub(crate) fn grid_adjustment_along(&self, pull: Vec2, u: Vec2) -> f64 {
        [(pull.x, u.x), (pull.y, u.y)]
            .into_iter()
            .filter(|(p, c)| c.abs() > 1e-9 && (self.force_snap_to_grid || p.abs() <= self.grid_tolerance()))
            .map(|(p, c)| p / c)
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.0)
    }
    pub(crate) fn snap_grid_axis(&self, value: f64) -> f64 {
        let snapped = craft_geom::snap::snap_to_grid(value, self.grid_step(), 0.0);
        if self.force_snap_to_grid || (snapped - value).abs() <= self.grid_tolerance() { snapped } else { value }
    }
    pub(crate) fn snap_grid_point(&self, point: Point) -> Point {
        Point::new(self.snap_grid_axis(point.x), self.snap_grid_axis(point.y))
    }
    /// The selection tolerance in document units ([`Self::selection_tolerance`]).
    pub fn pick_tol(&self) -> f64 {
        self.tol(self.selection_tolerance)
    }
    /// How near (document units) a press picks an anchor or a direction handle's end: the
    /// selection tolerance, but at least 2 px past the drawn point, so a point is easy to catch
    /// and wins over the segments through it, which are tested after it (#593).
    pub fn point_tol(&self) -> f64 {
        // Anchors are drawn 5 px wide at the default Size 3, stepped by `anchor_size_delta`.
        let half = (5.0 + anchor_size_delta(self.anchor_size)) / 2.0;
        self.tol(self.selection_tolerance.max(half + 2.0))
    }
    /// Whether a tool that looks for art under its gesture may change an object: it is editable
    /// ([`Document::editable`]), and in isolation mode it is the isolated object or inside it.
    pub fn editable_in_isolation(&self) -> impl Fn(NodeId) -> bool + '_ {
        let editable = self.doc.editable();
        move |id| editable(id) && in_isolation(self.doc, self.isolation, id)
    }
    pub fn hit_options(&self) -> vectorcraft_doc::hit::HitOptions {
        vectorcraft_doc::hit::HitOptions {
            tol: self.pick_tol(),
            outline: self.outline,
            path_only: self.path_only,
            painted_live_art_only: false,
            fill_only: false,
            painted_coverage: false,
            hides_below: false,
            erases_below: false,
            hide_templates: false,
            type_path_only: self.type_path_only,
            scope: self.isolation,
            skip_guides: !self.guides_pickable,
            clip_outlines: false,
            area_type_interior: false,
            ignore_layer_preview: false,
            unfilled_interiors: false,
        }
    }

    /// [`Self::hit_options`] for the selection tools (Selection, Direct Selection, Group
    /// Selection): a clipping path is also hit on its outline ([`HitOptions::clip_outlines`]), and
    /// with Select Inside Unfilled Shapes on ([`Self::unfilled_interiors`]), an unfilled closed path
    /// is hit inside where nothing else is hit, unless Object Selection by Path Only is on
    /// ([`HitOptions::unfilled_interiors`]).
    /// Only for what a press or a hover selects: loaded text acts on what is drawn and takes
    /// [`Self::hit_options`], and a double-click or a guide's release takes
    /// [`Self::double_click_hit_options`].
    ///
    /// [`HitOptions::clip_outlines`]: vectorcraft_doc::hit::HitOptions::clip_outlines
    /// [`HitOptions::unfilled_interiors`]: vectorcraft_doc::hit::HitOptions::unfilled_interiors
    pub fn selection_hit_options(&self) -> vectorcraft_doc::hit::HitOptions {
        vectorcraft_doc::hit::HitOptions {
            clip_outlines: true,
            unfilled_interiors: self.unfilled_interiors,
            painted_live_art_only: self.painted_live_art_only,
            ..self.hit_options()
        }
    }

    /// [`Self::hit_options`] for a double-click with a selection tool: it acts on what is drawn, not
    /// on a clipping path's outline, and passes through the gaps of a blend or an envelope where a
    /// press does ([`Self::painted_live_art_only`]).
    pub fn double_click_hit_options(&self) -> vectorcraft_doc::hit::HitOptions {
        vectorcraft_doc::hit::HitOptions { painted_live_art_only: self.painted_live_art_only, ..self.hit_options() }
    }
}

/// The arrow keys' step: the keyboard increment, ×10 with Shift (`big`) and ÷10 with Ctrl/Cmd
/// (`fine`), so Shift+Ctrl+arrow moves by one increment. Divided, not multiplied by 0.1, so a tenth
/// of a 1 pt increment is the nearest `f64` to 0.1.
pub fn nudge_step(increment: f64, big: bool, fine: bool) -> f64 {
    match (big, fine) {
        (true, true) => increment,
        (true, false) => increment * 10.0,
        (false, true) => increment / 10.0,
        (false, false) => increment,
    }
}
