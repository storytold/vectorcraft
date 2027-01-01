//! The selection's marks over the document: outlines, anchors and handles, the hover outline, and the dots (the
//! centre point, point type's origin, the key anchor). Each rule is a function of the app that returns what to draw;
//! `show` hands the results to the framework's controls, which keep what they stroke between passes.

use std::borrow::Cow;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use craft::behavior::Input;
use craft::behavior::{CanvasView, Metrics};
use craft::draw::ui::{
    AnchorsShown, EditPath, EditSubpath, HandleSide, HandleStyle, HandlesShown, Knot, KnotRef, MAX_ANCHORS, PathOptionsSettings, PathSelection,
    SegmentMark,
};
use craft::theme::Srgba;
use craft::ui::canvas::{CanvasSpace, canvas_space};
use craft::ui::canvas_controls::{HoverOutline, HoverShape, SelectionOutline, line_run, path_runs};
use craft::ui::contract::{Access, Common, Component, Cx, MeasureCx, PaintUi, Props as _, Role, Show as _, Styled as _};
use craft::ui::runtime::env::Env;
use craft::ui::style::{ComponentStyle, DataColor, StyleCx};
use craft_geom::{Affine, AnchorKind, BezPath, PathData, PathEl, Point, SubPath, Vec2};
use egui::{Color32, Rect, Response, Shape, Stroke, StrokeKind, vec2};
use vectorcraft_doc::hit::{drawn_object, placed_within};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, SymbolBoxes, artboard_holds};
use vectorcraft_engine::{DocState, Prefs, ViewInfo};
use vectorcraft_render::RenderOptions;
use vectorcraft_tools::{ContinuedEnd, HoverTarget, Mods};

use crate::caches::{HoverOutlineCache, HoverOutlineKey, Hovered};
use crate::panels::memo::Memo;

use super::cursor::ViewKey;
use super::outline::{
    ViewHides, c32, linked_crosses, node_outline, node_outline_with_baselines, selection_hit_at, too_many_anchors, too_many_marks,
    too_many_to_mark_anchors, view_hides, walk_drawn,
};
// PLAN: `BodyKind`, `Win` and `ViewKey::from(CanvasView)` are canvas-w10's (cv.S1, S2, S5); their paths here follow the contract.
use super::{BodyKind, VectorcraftApp, Win};
// PLAN: `anchors` takes `tool_points` because the Curvature tool's own points come from `session.overlays`, which only `show` may call (`&mut app`).

/// The anchor square's side at Selection & Anchor Display › Size 3, the default, in points, under a tool that edits
/// anchors ([`vectorcraft_tools::catalog::edits_anchors`]).
const ANCHOR_AT_DEFAULT_SIZE: f32 = 5.0;
/// How many points smaller the anchor squares are under a tool that does not edit anchors, such as the Selection tool.
const SELECTING_ANCHOR_SHRINK: f32 = 1.0;
/// How many points bigger than the other selected anchors the key anchor's square is drawn.
const KEY_ANCHOR_GROW: f32 = 2.0;
/// The gap between the key anchor's square and the frame drawn around it.
const KEY_ANCHOR_GAP: f32 = 2.0;
/// The radius of point type's origin dot, in points.
const ORIGIN_RADIUS: f32 = 2.5;
/// The radius of the ring around the first anchor of a path (Selection & Anchor Display › Mark the First Anchor of
/// Selected Paths) at the default anchor size, in points. It grows with the anchors, so that they stay inside it.
const START_RING_RADIUS: f32 = 10.0;
/// The lines of that ring, from the first drawn to the last: their widths in points and colors. The red line has a white
/// line and a black one on both sides, so it stands out on art of any color.
const START_RING_LINES: [(f32, Color32); 3] = [(8.0, Color32::BLACK), (6.0, Color32::WHITE), (3.0, Color32::from_rgb(0xe8, 0x11, 0x2d))];
/// The most rings the canvas draws at once. With more of them in view it draws none.
const MAX_START_RINGS: usize = 500;

/// The outlines of the selected objects in one layer colour, as the `SelectionOutline` takes them.
pub(super) struct Outlined {
    /// The layer colour of every path in it.
    pub color: Color32,
    /// The outlines, in document units.
    pub paths: Vec<BezPath>,
    /// The key object's outline, drawn after the paths at the heavy stroke.
    pub key: Option<BezPath>,
    /// [`outline_revision`] of `paths`, `key` and `color`.
    pub revision: u64,
}

/// The selected segments of each path, by the path's key.
type SelectedSegments = BTreeMap<u64, Vec<KnotRef>>;

/// A path's anchors to show by (subpath, anchor), in order, with whether each is selected.
type MarkedAnchors = BTreeMap<(usize, usize), (Knot, bool)>;

/// What the anchors layer draws: the paths with their anchors, which are selected, and how they look.
pub(super) struct Anchors {
    /// The paths whose anchors show, keyed by node id.
    pub paths: Vec<EditPath>,
    /// The selected anchors of the paths without a selected segment, and the first selected segment, as a
    /// [`PathSelection`] holds one. `segments` has them all, and `plain` the filled anchors of their paths.
    pub selection: PathSelection,
    /// Every selected segment, by the key of its path in `paths`.
    pub segments: SelectedSegments,
    /// The paths whose anchors show selected without direction handles: paths selected whole, or inside a container
    /// selected whole, under a tool that does not edit anchors, and the paths inside a container selected whole under
    /// one that does ([`vectorcraft_tools::catalog::edits_anchors`]). For a path with selected segments, the ends of the
    /// segments and the anchors selected beside them, each a subpath of one point.
    pub plain: Vec<EditPath>,
    /// Every anchor of `plain`, selected.
    pub plain_selection: PathSelection,
    /// Anchors as squares, or as circles under the Curvature tool.
    pub shown: AnchorsShown,
    /// Whose direction handles show, beside the selected segments' ([`Self::segment_handles`]).
    pub handles: HandlesShown,
    /// Whether selected segments show their direction handles, according to the display preference and the tool.
    pub segment_handles: bool,
    /// Whether more than one point is selected ([`vectorcraft_tools::direct::several_points_selected`]):
    /// `HandlesShown::OneAnchor` then shows no anchor's handles.
    pub several: bool,
    /// How a selected segment shows.
    pub segment_mark: SegmentMark,
    /// The user's anchor size and handle style.
    pub options: PathOptionsSettings,
}

/// The dots of the selection: where each is, in document units, and its layer colour.
#[derive(Default)]
pub(super) struct Dots {
    /// Point type's origin.
    pub origins: Vec<(Point, Color32)>,
    /// The centre point of an object that shows it (Attributes › Show Center).
    pub centers: Vec<(Point, Color32)>,
    /// The key anchor (Align to Key Anchor).
    pub key_anchor: Option<(Point, Color32)>,
    /// Points bigger or smaller than the default anchor size.
    pub grow: f32,
    /// The registration point of a selected symbol instance.
    pub registrations: Vec<(Point, Color32)>,
    /// The anchors with a ring: the first one of each selected path ([`path_starts`]).
    pub starts: Vec<Point>,
}

impl Dots {
    /// Whether there is nothing to draw, with the registration points drawn only if `registrations_visible`.
    fn is_empty(&self, registrations_visible: bool) -> bool {
        self.centers.is_empty()
            && self.origins.is_empty()
            && (!registrations_visible || self.registrations.is_empty())
            && self.key_anchor.is_none()
            && self.starts.is_empty()
    }
}

/// A hash of what a `SelectionOutline` is given: every element of `paths` and of `key`, the element kinds, and
/// `extra` (the colour). It holds nothing alive, and two equal inputs give one value, so the framework may keep what
/// it stroked while the revision stays.
pub(super) fn outline_revision(paths: &[BezPath], key: Option<&BezPath>, extra: impl Hash) -> u64 {
    fn add(path: &BezPath, hasher: &mut DefaultHasher) {
        let mut point = |p: &Point| {
            p.x.to_bits().hash(hasher);
            p.y.to_bits().hash(hasher);
        };
        let mut kinds = Vec::with_capacity(path.elements().len());
        for el in path.elements() {
            match el {
                PathEl::MoveTo(a) => (kinds.push(0u8), point(a)),
                PathEl::LineTo(a) => (kinds.push(1), point(a)),
                PathEl::QuadTo(a, b) => (kinds.push(2), [a, b].into_iter().for_each(&mut point)),
                PathEl::CurveTo(a, b, c) => (kinds.push(3), [a, b, c].into_iter().for_each(&mut point)),
                PathEl::ClosePath => (kinds.push(4), ()),
            };
        }
        // The element kinds, so equal points under other kinds hash apart.
        kinds.hash(hasher);
    }
    let mut hasher = DefaultHasher::new();
    paths.len().hash(&mut hasher);
    paths.iter().for_each(|path| add(path, &mut hasher));
    key.is_some().hash(&mut hasher);
    if let Some(key) = key {
        add(key, &mut hasher);
    }
    extra.hash(&mut hasher);
    hasher.finish()
}

/// The Path Options the anchors layer draws with under `tool`: Selection & Anchor Display › Size (1–7: 1.5 pt per step
/// below the default Size 3 so Size 1 reaches 2.0 pt, and 1.0 pt per step above up to 9.0 pt) and Handles. Anchors are
/// [`SELECTING_ANCHOR_SHRINK`] smaller under a tool that does not edit anchors. One builder, so every overlay reads
/// the preference the same way.
#[allow(clippy::field_reassign_with_default)] // `PathOptionsSettings` is non-exhaustive: no struct literal outside its crate
pub(super) fn path_options(prefs: &Prefs, tool: &str) -> PathOptionsSettings {
    let mut options = PathOptionsSettings::default();
    let shrink = if vectorcraft_tools::catalog::edits_anchors(tool) { 0.0 } else { SELECTING_ANCHOR_SHRINK };
    options.anchor_size = Some(ANCHOR_AT_DEFAULT_SIZE - shrink + grow(prefs));
    options.handles = match prefs.handle_style.as_str() {
        "hollow" => HandleStyle::Hollow,
        "large" => HandleStyle::Large,
        _ => HandleStyle::Solid,
    };
    options
}

/// The side of the bounding box's corner and side handles: `theme_side` (the theme's `size.handle.md`) at the default
/// Size, stepped by [`vectorcraft_tools::anchor_size_delta`] for Selection & Anchor Display › Size, as the anchors grow.
/// The tools take a press on the handles at the same side ([`vectorcraft_tools::box_handle_side`]).
pub(super) fn box_handle_side(prefs: &Prefs, theme_side: f32) -> f32 {
    vectorcraft_tools::box_handle_side(f64::from(theme_side), prefs.anchor_size) as f32
}

/// Points bigger (or smaller) than the default size (Size 3 = 5.0 pt): steps down by 1.5 pt for Sizes 1–2
/// (`2.0 pt` and `3.5 pt`) and up by 1.0 pt for Sizes 4–7 (`6.0–9.0 pt`).
fn grow(prefs: &Prefs) -> f32 {
    vectorcraft_tools::anchor_size_delta(prefs.anchor_size) as f32
}

/// An ordinary symbol instance in a visible layer or group whose artwork is outlined.
struct OutlineRegistration {
    at: Point,
    template: bool,
}

/// Collect registration points from ordinary layer and group contents, respecting each layer's Preview option.
fn outline_registrations(doc: &Document, outline: bool) -> Vec<OutlineRegistration> {
    fn walk(
        doc: &Document,
        symbols: &vectorcraft_doc::SymbolBoxes<'_>,
        node: &vectorcraft_doc::Node,
        outline: bool,
        template: bool,
        out: &mut Vec<OutlineRegistration>,
    ) {
        if !node.visible {
            return;
        }
        match &node.kind {
            NodeKind::Layer { preview, template: layer_template, .. } => {
                // Template layers stay in Preview; other layers inherit Outline or choose it themselves.
                let outline = !layer_template && (outline || !preview);
                let template = template || *layer_template;
                for child in node.drawn_children() {
                    walk(doc, symbols, child, outline, template, out);
                }
            }
            NodeKind::Group { .. } => {
                for child in node.drawn_children() {
                    walk(doc, symbols, child, outline, template, out);
                }
            }
            NodeKind::SymbolInstance { symbol, .. } if outline && symbols.symbol(symbol).is_some() => {
                if let Some(at) = doc.instance_registration_point(node, symbols) {
                    out.push(OutlineRegistration { at, template });
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    if !doc.symbols.is_empty() {
        let symbols = doc.symbol_boxes();
        for layer in &doc.layers {
            walk(doc, &symbols, layer, outline, false, &mut out);
        }
    }
    out
}

/// Registration marks are screen overlays, independent of document zoom or the artwork's raster cache.
fn registration_shapes(center: egui::Pos2, arm: f32, color: Color32) -> [Shape; 2] {
    let stroke = Stroke::new(1.0, color);
    [vec2(arm, 0.0), vec2(0.0, arm)].map(|arm| Shape::line_segment([center - arm, center + arm], stroke))
}

/// The small registration marks of window `win`'s document in Outline view also show when selection edges are hidden.
/// Keep the document positions between frames, separately for Preview and Outline, as the other document memos do.
pub(super) fn show_outline_registrations(app: &VectorcraftApp, ui: &egui::Ui, space: &CanvasSpace, win: Win) {
    let (Some(st), Some(shown)) = (app.session.documents().get(win.0), crate::doc_windows::view(app, win)) else { return };
    if st.doc.symbols.is_empty()
        || (super::shows_current(app, win) && super::revolve_editing(app))
        || st.isolation.is_some()
        || st.doc.pattern_edit.is_some()
        || st.doc.symbol_edit.is_some()
        || st.doc.mask_edit.is_some()
        || app.ui.screen_mode == 3
        || app.ui.view.trim_view
        || hidden(app, st)
    {
        return;
    }
    thread_local! {
        static MARKS: std::cell::RefCell<[Memo<Document, Vec<OutlineRegistration>>; 2]> = Default::default();
    }
    let outline = shown.outline;
    let marks = MARKS.with(|memo| memo.borrow_mut()[usize::from(outline)].get(&st.doc, st.revision, || outline_registrations(&st.doc, outline)));
    let painter = ui.painter().with_clip_rect(space.view.rect);
    let near = space.view.rect.expand(3.0);
    for mark in marks.iter().filter(|mark| app.ui.view.templates || !mark.template) {
        let center = space.view.to_screen(mark.at);
        if near.contains(center) {
            for shape in registration_shapes(center, 2.0, Color32::BLACK) {
                painter.add(shape);
            }
        }
    }
}

/// The most centers View › Show Object Centers paints without leaving any out ([`centers_in_view`]).
const MOST_OBJECT_CENTERS: usize = 20_000;

/// Centers and layer colors for visible art, scoped to `root` when given.
fn object_centers(doc: &Document, root: Option<NodeId>, hides: ViewHides, opts: &RenderOptions) -> Vec<(Point, Color32)> {
    centers_by_object(doc, root, hides, opts).into_iter().map(|(_, at, color)| (at, color)).collect()
}

/// [`object_centers`], each with its object.
fn centers_by_object(doc: &Document, root: Option<NodeId>, hides: ViewHides, opts: &RenderOptions) -> Vec<(NodeId, Point, Color32)> {
    fn shows_child_centers(node: &Node, opts: &RenderOptions) -> bool {
        // Envelopes and repeats draw evaluated art. A source-only trace draws no traced shapes.
        let view = opts.trace_view(node);
        (view.shows_result() || view.shows_outlines()) && !matches!(node.kind, NodeKind::Envelope { .. } | NodeKind::Repeat(_))
    }

    /// The Outline state of each pass that draws the members of `node`: on by the layer's options or as the traced
    /// shapes of a view that shows their outlines. A view that shows the result under the outlines draws them twice.
    fn outlines_inside(node: &Node, opts: &RenderOptions) -> &'static [bool] {
        let view = opts.trace_view(node);
        match (opts.layer_outline(node), view.shows_result(), view.shows_outlines()) {
            (true, ..) | (false, false, true) => &[true],
            (false, true, true) => &[false, true],
            (false, _, false) => &[false],
        }
    }

    fn with_outline(opts: &RenderOptions, outline: bool) -> std::borrow::Cow<'_, RenderOptions> {
        if outline == opts.outline { std::borrow::Cow::Borrowed(opts) } else { std::borrow::Cow::Owned(RenderOptions { outline, ..opts.clone() }) }
    }

    /// Drops the centers from `start` on of an object that has the same one since then: the passes of one view share
    /// most of them. Other objects keep theirs, also at the same place.
    fn drop_repeats(centers: &mut Vec<(NodeId, Point, Color32)>, start: usize) {
        let mut seen = std::collections::HashSet::new();
        let found = centers.split_off(start);
        centers.extend(found.into_iter().filter(|(id, at, color)| seen.insert((*id, at.x.to_bits(), at.y.to_bits(), *color))));
    }

    // Each split excludes its source rectangle from the traced art.
    type SourceClips = Vec<(Affine, craft_geom::Rect)>;
    fn walk(
        node: &Node,
        color: Color32,
        symbols: &SymbolBoxes<'_>,
        hides: ViewHides,
        opts: &RenderOptions,
        clips: &mut SourceClips,
        out: &mut Vec<(NodeId, Point, Color32)>,
    ) {
        let color = if let NodeKind::Layer { color, .. } = &node.kind { c32(color.rgb()) } else { color };
        let split = opts.trace_split_source(node).map(|(xf, rect)| (xf.inverse(), rect));
        let mut mark = |node: &Node, part: Option<&(Affine, craft_geom::Rect)>| {
            let inside = |at: Point, (to_source, rect): &(Affine, craft_geom::Rect)| rect.contains(*to_source * at);
            if node.shows_center()
                && let Some(at) = node.center_point_with(symbols)
                && !clips.iter().any(|clip| inside(at, clip))
                && part.is_none_or(|part| inside(at, part))
            {
                out.push((node.id, at, color));
            }
        };
        mark(node, None);
        // A trace view draws the source image apart from the traced shapes, in a split on its own side.
        let source = opts.trace_view_source(node);
        if let Some(source) = source {
            mark(source, split.as_ref());
        }
        if !shows_child_centers(node, opts) {
            return;
        }
        let clip_count = clips.len();
        clips.extend(split);
        let source = source.map(|source| source.id);
        // The object's own view can keep a trace's hidden source among the children while Outline draws the result.
        let every_child = matches!(node.kind, NodeKind::Compound { .. });
        let start = out.len();
        let passes = outlines_inside(node, opts);
        for &outline in passes {
            let opts = with_outline(opts, outline);
            for child in hides.children(node).filter(|child| (child.visible || every_child) && source != Some(child.id)) {
                walk(child, color, symbols, hides, &opts, clips, out);
            }
        }
        if passes.len() > 1 {
            drop_repeats(out, start);
        }
        clips.truncate(clip_count);
    }
    let shown = |node: &Node| node.visible && !node.hidden_by_view(hides.templates, hides.guides);
    let symbols = doc.symbol_boxes();
    let mut out = Vec::new();
    if let Some(id) = root {
        let Some(path) = doc.ancestry(id) else { return out };
        // The passes that draw the object, each with the splits around it: at most one in Preview, and those in Outline
        // that differ in their splits.
        let mut passes: Vec<(bool, SourceClips)> = vec![(opts.outline, Vec::new())];
        for ancestor in path {
            let Some(node) = doc.node(ancestor).filter(|node| shown(node)) else { return out };
            if ancestor == id {
                continue;
            }
            let mut inside: Vec<(bool, SourceClips)> = Vec::new();
            for (outline, mut clips) in passes {
                let opts = with_outline(opts, outline);
                if !shows_child_centers(node, &opts) {
                    continue;
                }
                if let Some((xf, rect)) = opts.trace_split_source(node) {
                    let placed = vectorcraft_doc::hit::drawn_transform(doc, ancestor) * xf;
                    clips.push((placed.inverse(), rect));
                }
                for &outline in outlines_inside(node, &opts) {
                    // test-lint: allow repeat-scan-in-loop the list holds at most one pass for each trace around the object
                    if !inside.contains(&(outline, clips.clone())) {
                        inside.push((outline, clips.clone()));
                    }
                }
            }
            passes = inside;
        }
        if let Some(node) = drawn_object(doc, id) {
            for (outline, mut clips) in passes {
                walk(&node, c32(doc.layer_color(id)), &symbols, hides, &with_outline(opts, outline), &mut clips, &mut out);
            }
            drop_repeats(&mut out, 0);
        }
        return out;
    }
    let mut clips = Vec::new();
    for layer in doc.layers.iter().filter(|layer| shown(layer)) {
        let placed = placed_within(layer);
        walk(placed.as_ref().unwrap_or(layer), Color32::BLACK, &symbols, hides, opts, &mut clips, &mut out);
    }
    out
}

/// Artboard bounds split by their centers along the wider axis.
enum CenterArtboards {
    Board(craft_geom::Rect),
    Branch(craft_geom::Rect, Box<[Self; 2]>),
}

impl CenterArtboards {
    fn new(rects: &mut [craft_geom::Rect]) -> Option<Self> {
        let bounds = rects.iter().copied().reduce(|a, b| a.union(b))?;
        if rects.len() == 1 {
            return Some(Self::Board(bounds));
        }
        let axis = |rect: &craft_geom::Rect| if bounds.width() >= bounds.height() { rect.center().x } else { rect.center().y };
        let mid = rects.len() / 2;
        rects.select_nth_unstable_by(mid, |a, b| axis(a).total_cmp(&axis(b)));
        let (left, right) = rects.split_at_mut(mid);
        Some(Self::Branch(bounds, Box::new([Self::new(left)?, Self::new(right)?])))
    }

    fn contains(&self, at: Point) -> bool {
        match self {
            Self::Board(rect) => artboard_holds(*rect, at),
            Self::Branch(bounds, children) => artboard_holds(*bounds, at) && children.iter().any(|child| child.contains(at)),
        }
    }
}

/// The `centers` whose marks, `side` points across, show in `view`. Of more than [`MOST_OBJECT_CENTERS`], the first in
/// each square of the page as big as a mark, so that the marks painted are limited by the size of the canvas. The
/// squares stay in place on the page while the view pans.
fn centers_in_view(centers: &[(Point, Color32)], view: &CanvasView, side: f32) -> Vec<(Point, Color32)> {
    let near = view.rect.expand(side / 2.0);
    let to_screen = view.affine();
    let in_view = |at: Point| {
        let on_screen = to_screen * at;
        near.contains(egui::pos2(on_screen.x as f32, on_screen.y as f32))
    };
    let mut shown: Vec<(Point, Color32)> = centers.iter().filter(|(at, _)| in_view(*at)).copied().collect();
    if shown.len() > MOST_OBJECT_CENTERS {
        let mut taken = HashSet::new();
        let square = |v: f64| (v * view.zoom / f64::from(side)).floor() as i64;
        shown.retain(|(at, _)| taken.insert((square(at.x), square(at.y))));
    }
    shown
}

/// One window's cached object center positions and layer colors.
pub(crate) struct ObjectCenters {
    doc: Weak<Document>,
    stamp: u64,
    centers: Vec<(Point, Color32)>,
}

#[cfg(test)]
thread_local! {
    static CENTERS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Draws and describes the visible object center marks in `win`.
pub(super) fn show_object_centers(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, win: Win, kind: BodyKind) {
    let flags = &app.ui.view;
    if !flags.object_centers || !flags.edges || app.ui.presenting() || (super::shows_current(app, win) && super::revolve_editing(app)) {
        return;
    }
    let Some(st) = app.session.documents().get(win.0).filter(|st| !hidden(app, st)) else { return };
    let hides = view_hides(app);
    let root = match &st.doc.pattern_edit {
        Some(edit) => Some(st.isolation.filter(|id| st.doc.ancestry(*id).is_some_and(|path| path.contains(&edit.layer))).unwrap_or(edit.layer)),
        None => st.isolation,
    };
    let (outline, trace_source) = super::raster::canvas_trace_inputs(app, (kind == BodyKind::Pane).then_some(win));
    let opts = super::raster::trace_options(outline, trace_source);
    let mut stamp = DefaultHasher::new();
    let trim = flags.trim_view && !st.doc.artboards.is_empty();
    (st.revision, root, hides.templates, hides.guides, trim, vectorcraft_text::shared_layout_inputs()).hash(&mut stamp);
    (opts.outline, &opts.trace_source).hash(&mut stamp);
    let stamp = stamp.finish();
    let memo = &mut app.canvas.object_centers;
    if memo.as_ref().is_none_or(|memo| memo.doc.as_ptr() != Arc::as_ptr(&st.doc) || memo.stamp != stamp) {
        #[cfg(test)]
        CENTERS_BUILT.with(|count| count.set(count.get() + 1));
        let mut centers = object_centers(&st.doc, root, hides, &opts);
        if trim {
            let mut rects: Vec<_> = st.doc.artboards.iter().map(|board| board.rect).collect();
            if let Some(artboards) = CenterArtboards::new(&mut rects) {
                centers.retain(|(at, _)| artboards.contains(*at));
            }
        }
        *memo = Some(ObjectCenters { doc: Arc::downgrade(&st.doc), stamp, centers });
    }
    let grow = grow(&app.session.prefs);
    let side = selection_dot_side(Env::of(ui).tokens.tokens().size.handle.sm, grow);
    let centers = centers_in_view(memo.as_ref().map_or(&[], |memo| memo.centers.as_slice()), &space.view, side);
    if !centers.is_empty() {
        describe_centers(ui, space.view.rect, centers.len(), super::canvas_id(win));
        let dots = Dots { centers, grow, ..Dots::default() };
        SelectionDots { common: Common::new(), dots: &dots, registrations_visible: false }.label("Object centers").show_at(ui, space.view.rect);
    }
}

/// Tells screen readers that the canvas `canvas`, at `rect`, shows the marks of `count` object centers.
fn describe_centers(ui: &egui::Ui, rect: Rect, count: usize, canvas: egui::Id) {
    let id = canvas.with("object centers");
    ui.ctx().register_accesskit_parent(id, canvas);
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::GraphicsObject);
        node.set_label(tl!("Object Centers"));
        node.set_value(count.to_string());
        node.set_read_only();
        node.set_bounds(egui::accesskit::Rect { x0: rect.min.x.into(), y0: rect.min.y.into(), x1: rect.max.x.into(), y1: rect.max.y.into() });
    });
}

/// The mark rules do not apply to document `st`: it is the current one, and Halftone Preview selects its dots, whose
/// marks would hide the art.
fn hidden(app: &VectorcraftApp, st: &DocState) -> bool {
    app.session.active().is_some_and(|current| current.uid == st.uid) && crate::dialogs::halftone::previewing(app)
}

/// Whether the selection has too many points to outline and cross in `app`'s view: its bounds stand for it.
fn too_big(app: &VectorcraftApp, st: &DocState) -> bool {
    too_many_marks(st.selection.objects.iter().filter_map(|id| st.doc.node(*id)), view_hides(app))
}

/// Whether the selection has too many points for all its anchors and handles to be marked in `app`'s view: its outlines
/// still show, and so do the anchors of [`dense_anchors`].
fn too_many_to_mark(app: &VectorcraftApp, st: &DocState) -> bool {
    too_many_to_mark_anchors(st.selection.objects.iter().filter_map(|id| st.doc.node(*id)), view_hides(app))
}

/// The rectangle of `bounds` as a path.
fn bounds_path(bounds: craft_geom::Rect) -> BezPath {
    craft_geom::shapes::rectangle(bounds).to_bezpath()
}

/// The group of `out` in layer colour `color`, added when there is none.
fn group(out: &mut Vec<Outlined>, color: Color32) -> &mut Outlined {
    let at = out.iter().position(|o| o.color == color).unwrap_or_else(|| {
        out.push(Outlined { color, paths: vec![], key: None, revision: 0 });
        out.len() - 1
    });
    &mut out[at]
}

/// The outlines of the selection, one [`Outlined`] per layer colour: each selected object's outline and the lines
/// across its linked images and placed documents (the bounds of all of them when they have too many points), the spine of each selected blend, and the key object's outline (its
/// bounds when it has too many points). Nothing during Halftone Preview.
pub(super) fn outlines(app: &VectorcraftApp, st: &DocState) -> Vec<Outlined> {
    let mut out: Vec<Outlined> = vec![];
    if hidden(app, st) {
        return out;
    }
    let (sel, boxes, hides) = (&st.selection, st.doc.node_boxes(), view_hides(app));
    let color_of = |id: NodeId| c32(st.doc.layer_color(id));
    if too_big(app, st) {
        // The cache is warmed by `show`; a test or a miss measures again.
        let bounds = match app.canvas.selection_bounds {
            Some((key, bounds)) if key == (st.uid, st.revision) => bounds,
            _ => st.doc.bounds_of(&sel.objects, true),
        };
        if let Some((bounds, id)) = bounds.zip(sel.objects.first()) {
            group(&mut out, color_of(*id)).paths.push(bounds_path(bounds));
        }
    } else {
        for id in &sel.objects {
            let Some(node) = drawn_object(&st.doc, *id) else { continue };
            // Linked images and placed documents are also crossed from corner to corner.
            for path in [node_outline(&node, &boxes, hides), linked_crosses(&node, hides)] {
                if !path.elements().is_empty() {
                    group(&mut out, color_of(*id)).paths.push(path);
                }
            }
        }
        for (blend, spine) in blend_spines(st) {
            group(&mut out, color_of(blend)).paths.push(spine.to_bezpath());
        }
    }
    if let Some((key, node)) = sel.key.and_then(|key| Some((key, drawn_object(&st.doc, key)?))) {
        let path = if too_many_anchors([&*node], hides) {
            node.geometric_bounds_with(boxes.of(&node)).map(bounds_path)
        } else {
            Some(node_outline(&node, &boxes, hides))
        };
        if let Some(path) = path {
            group(&mut out, color_of(key)).key = Some(path);
        }
    }
    for o in &mut out {
        o.revision = outline_revision(&o.paths, o.key.as_ref(), o.color.to_array());
    }
    out
}

/// The spine of each selected blend, or of the blend a selected key object belongs to, with the blend's id.
fn blend_spines(st: &DocState) -> Vec<(NodeId, PathData)> {
    let is_blend = |id: &NodeId| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }));
    let mut seen: HashSet<NodeId> = HashSet::new();
    let mut spines = vec![];
    for id in &st.selection.objects {
        let Some(blend) = [Some(*id), st.doc.parent_of(*id)].into_iter().flatten().find(is_blend).filter(|b| seen.insert(*b)) else { continue };
        let Some(NodeKind::Blend { children, spec }) = st.doc.node(blend).map(|n| &n.kind) else { continue };
        if let Some((path, _)) = vectorcraft_doc::live::blend_spine(children, spec) {
            spines.push((blend, path));
        }
    }
    spines
}

/// `color` as the framework's colour.
fn srgba(color: Color32) -> Srgba {
    let channel = |c: u8| f32::from(c) / 255.0;
    Srgba::rgb(channel(color.r()), channel(color.g()), channel(color.b()))
}

/// `path` as a path the anchors layer edits, keyed `key`, in `color`.
fn edit_path(key: u64, path: &PathData, color: Color32) -> EditPath {
    let subpaths = path
        .subpaths
        .iter()
        .map(|sp| {
            let knots = sp.anchors.iter().map(|a| Knot::new(a.p, a.h_in, a.h_out, a.kind == AnchorKind::Smooth)).collect();
            EditSubpath::new(knots, sp.closed)
        })
        .collect();
    EditPath::new(key, subpaths).colored(Some(srgba(color)))
}

/// The points of a gradient mesh, an envelope's mesh or a top object's outline, each an open subpath of one corner anchor.
fn grid_path(key: u64, points: impl Iterator<Item = Point>, color: Color32) -> EditPath {
    let subpaths = points.map(|p| EditSubpath::new(vec![Knot::corner(p)], false)).collect();
    EditPath::new(key, subpaths).colored(Some(srgba(color)))
}

/// The subpaths of `path` whose points are all in one place, such as a single anchor: their outline has no length, so
/// only an anchor mark shows where they are.
fn points_only(path: &PathData) -> PathData {
    let in_one_place = |sp: &&SubPath| {
        sp.anchors.first().is_some_and(|first| {
            let at = first.p;
            // An open path's outline does not use the outer handles of its ends.
            sp.anchors.len() == 1
                || sp
                    .anchors
                    .iter()
                    .enumerate()
                    .all(|(i, a)| a.p == at && !(a.has_in() && sp.has_segment(i, false)) && !(a.has_out() && sp.has_segment(i, true)))
        })
    };
    PathData::new(path.subpaths.iter().filter(in_one_place).cloned().collect())
}

/// Whether `tool` leaves out the anchors of objects selected whole: the Selection tool and the shape tools that show the
/// selection's bounding box ([`vectorcraft_tools::shape::shows_shape_widgets`]), with Selection & Anchor Display › Hide
/// Anchor Points with the Selection and Shape Tools on.
fn hides_whole_anchors(prefs: &Prefs, tool: &str) -> bool {
    prefs.hide_anchors_with_selection_and_shape_tools && (tool == "selection" || vectorcraft_tools::shape::shows_shape_widgets(tool))
}

/// The anchors that show for a selection with too many points to mark, each a subpath of its own: the selected anchors of
/// its paths ([`vectorcraft_tools::direct::marked_anchors`]), and beside them, hollow, the other anchors with a handle that
/// the tools drag ([`vectorcraft_tools::direct::handles_shown`]). Each has only the handles that show, so all of them are
/// drawn. A path selected whole has its anchors only when the tool `edits_anchors`. `of_anchors` is whether selected
/// anchors show their handles, and `segment_handles` whether selected segments do. Type on a path is left out, since the
/// tools draw its handles, but its anchors count.
fn dense_anchors(st: &DocState, edits_anchors: bool, of_anchors: bool, segment_handles: bool) -> (Vec<EditPath>, PathSelection) {
    use vectorcraft_tools::direct::{handles_shown, marked_anchors};
    let mut marked: HashMap<NodeId, MarkedAnchors> = HashMap::new();
    for (id, si, ai, a) in marked_anchors(&st.doc, &st.selection) {
        marked.entry(id).or_default().insert((si, ai), (Knot::corner(a.p), true));
    }
    for (id, si, ai, a) in handles_shown(&st.doc, &st.selection, of_anchors) {
        if !segment_handles && st.selection.segments.contains_key(&id) {
            continue;
        }
        let of_path = marked.entry(id).or_default();
        let picked = of_path.get(&(si, ai)).is_some_and(|(_, picked)| *picked);
        of_path.insert((si, ai), (Knot::new(a.p, a.h_in, a.h_out, a.kind == AnchorKind::Smooth), picked));
    }
    let mut paths = vec![];
    let mut chosen: Vec<(u64, Vec<KnotRef>)> = vec![];
    for &id in &st.selection.objects {
        let Some(of_path) = marked.remove(&id) else { continue };
        let is_path = st.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }));
        if !is_path || !(edits_anchors || st.selection.partial(id).is_some()) {
            continue;
        }
        chosen.push((id.0, of_path.values().enumerate().filter(|(_, (_, picked))| *picked).map(|(at, _)| KnotRef::new(at, 0)).collect()));
        let subpaths: Vec<EditSubpath> = of_path.into_values().map(|(knot, _)| EditSubpath::new(vec![knot], false)).collect();
        paths.push(EditPath::new(id.0, subpaths).colored(Some(srgba(c32(st.doc.layer_color(id))))));
    }
    let mut chosen = chosen.into_iter();
    let mut selection = chosen.next().map(|(key, knots)| PathSelection::new(Some(key), knots, None)).unwrap_or_default();
    selection.others = chosen.collect();
    (paths, selection)
}

/// The anchors and handles of the selection. An object selected whole has every anchor selected, and so do the
/// paths inside a group, compound path or clip group selected whole; with Direct Selection's partial selection only
/// the chosen anchors are, and a selected segment hollows the others. The handle display preference controls which
/// handles show. Selected segments also show their handles under tools that drag them
/// ([`vectorcraft_tools::catalog::drags_segment_handles`]). Partial selections and paths selected whole under a tool
/// that edits anchors are eligible to show anchor handles. Other paths go to [`Anchors::plain`].
/// Where `tool` hides them ([`hides_whole_anchors`]), an object selected whole shows no anchors except
/// those of [`points_only`], and a blend's spine shows none. `tool_points` is whether the tool draws its own points
/// (the Curvature tool while it draws), which leaves nothing here. `tool` is the tool whose marks show
/// ([`super::shown_tool`]). When the selection has too many points to mark ([`too_many_to_mark`]), only the selected
/// anchors and those whose handles can be dragged show ([`dense_anchors`]). Nothing during Halftone Preview.
pub(super) fn anchors(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool) -> Anchors {
    let curvature = tool == "curvature";
    let edits_anchors = vectorcraft_tools::catalog::edits_anchors(tool);
    let prefs = &app.session.prefs;
    // Shared points that a press of the Shared Points tool picks together count as one anchor.
    let one_point = || tool == vectorcraft_tools::shared::ID && vectorcraft_tools::shared::shows_one_point(&st.doc, &st.selection);
    let shows_handles = prefs.show_handles_multiple_anchors || one_point();
    let mut out = Anchors {
        paths: vec![],
        selection: PathSelection::default(),
        segments: SelectedSegments::new(),
        plain: vec![],
        plain_selection: PathSelection::default(),
        shown: if curvature { AnchorsShown::Curvature } else { AnchorsShown::All },
        handles: if shows_handles { HandlesShown::Selected } else { HandlesShown::OneAnchor },
        segment_handles: prefs.show_handles_multiple_anchors || vectorcraft_tools::catalog::drags_segment_handles(tool),
        several: !shows_handles && vectorcraft_tools::direct::several_points_selected(&st.doc, &st.selection),
        segment_mark: SegmentMark::Line,
        options: path_options(prefs, tool),
    };
    // `outlines` strokes each selected path once; the anchors layer adds no line of its own over it, only the selected
    // segments'.
    out.options.thickness = Some(0.0);
    if hidden(app, st) || (curvature && tool_points) {
        return out;
    }
    if too_many_to_mark(app, st) {
        (out.paths, out.selection) = dense_anchors(st, edits_anchors, !out.several, out.segment_handles);
        // The anchors have only the handles that show.
        out.handles = HandlesShown::All;
        return out;
    }
    let (sel, hides) = (&st.selection, view_hides(app));
    let hides_whole = hides_whole_anchors(prefs, tool);
    // The selected anchors by path, and the first selected segment with its path.
    let mut chosen: Vec<(u64, Vec<KnotRef>)> = vec![];
    let mut plain: Vec<(u64, Vec<KnotRef>)> = vec![];
    let mut segment: Option<(u64, KnotRef)> = None;
    for id in &sel.objects {
        let Some(node) = drawn_object(&st.doc, *id) else { continue };
        let partial = sel.partial(*id);
        let color = c32(st.doc.layer_color(*id));
        walk_drawn(&node, hides, &mut |c| {
            let envelope = vectorcraft_doc::live::envelope_overlay(c).and_then(|(_, grid)| grid);
            let grid = match &c.kind {
                NodeKind::Mesh(m) => Some(m),
                _ => envelope.as_ref(),
            };
            let unmarked = hides_whole && partial.is_none();
            if let Some(grid) = grid {
                // Lines between points that are all in one place have no length, so the points stay.
                let first = grid.points.first().map(|q| q.p);
                let in_one_place = || grid.points.iter().all(|q| first.is_some_and(|at| q.p.distance(at) <= craft_geom::EPS));
                if !unmarked || in_one_place() {
                    out.paths.push(grid_path(c.id.0, grid.points.iter().map(|q| q.p), color));
                }
                return;
            }
            // A top object envelope's points are the anchors of its outline.
            if let Some(path) = vectorcraft_doc::live::envelope_outline(c) {
                let points = if unmarked { Cow::Owned(points_only(path)) } else { Cow::Borrowed(path) };
                if !points.subpaths.is_empty() {
                    out.paths.push(grid_path(c.id.0, points.anchors().map(|(.., a)| a.p), color));
                }
                return;
            }
            let NodeKind::Path { path, .. } = &c.kind else { return };
            // A smart connector's route is generated: it shows its own handles, not anchors to edit.
            if c.extras().connector.is_some() {
                return;
            }
            let segments = sel.segments.get(&c.id);
            // Keep partial selections, selected segments, and paths selected whole under an anchor-editing tool
            // in the mark set that can show handles.
            if partial.is_none() && segments.is_none() && !(edits_anchors && c.id == *id) {
                let points = if unmarked { Cow::Owned(points_only(path)) } else { Cow::Borrowed(path) };
                if !unmarked || !points.subpaths.is_empty() {
                    out.plain.push(edit_path(c.id.0, &points, color));
                    plain.push((c.id.0, points.anchors().map(|(si, ai, _)| KnotRef::new(si, ai)).collect()));
                }
                return;
            }
            let edit = edit_path(c.id.0, path, color);
            if let Some(&(si, seg)) = segments.and_then(|s| s.iter().next()) {
                segment.get_or_insert((c.id.0, KnotRef::new(si, seg)));
                out.segments.insert(c.id.0, segments.into_iter().flatten().map(|&(si, seg)| KnotRef::new(si, seg)).collect());
                // The ends of the segments, and the anchors a marquee selected beside them, each once.
                let mut filled: BTreeSet<(usize, usize)> = sel.anchors.get(&c.id).into_iter().flatten().copied().collect();
                for &(si, seg) in segments.into_iter().flatten() {
                    if let Some((from, to)) = edit.subpaths.get(si).and_then(|subpath| subpath.segment_ends(seg)) {
                        filled.extend([(si, from), (si, to)]);
                    }
                }
                let points: Vec<EditSubpath> = filled
                    .into_iter()
                    .filter_map(|(si, ai)| edit.knot(KnotRef::new(si, ai)))
                    .map(|knot| EditSubpath::new(vec![Knot::corner(knot.anchor)], false))
                    .collect();
                if !points.is_empty() {
                    plain.push((c.id.0, (0..points.len()).map(|at| KnotRef::new(at, 0)).collect()));
                    out.plain.push(EditPath::new(c.id.0, points).colored(Some(Srgba::from(color))));
                }
            }
            out.paths.push(edit);
            // Beside a selected segment, the path's own anchors draw hollow under the filled ones above.
            if segments.is_some() {
                return;
            }
            let knots: Vec<KnotRef> = path
                .anchors()
                .filter(|(si, ai, _)| partial.is_none_or(|set| set.contains(&(*si, *ai))))
                .map(|(si, ai, _)| KnotRef::new(si, ai))
                .collect();
            if !knots.is_empty() {
                chosen.push((c.id.0, knots));
            }
        });
    }
    if !hides_whole {
        for (key, spine) in blend_spines(st) {
            out.paths.push(edit_path(key.0, &spine, c32(st.doc.layer_color(key))));
        }
    }
    // The path the overlay edits is the first segment's, else the first with selected anchors; the rest draw selected.
    let primary = segment.map(|(key, _)| key).or_else(|| chosen.first().map(|(key, _)| *key));
    let mut selection = PathSelection::new(
        primary,
        primary.and_then(|key| chosen.iter().find(|(k, _)| *k == key)).map(|(_, knots)| knots.clone()).unwrap_or_default(),
        segment.map(|(_, at)| at),
    );
    selection.others = by_key(chosen.into_iter().filter(|(key, _)| Some(*key) != primary));
    out.selection = selection;
    // `show` draws `plain` with `HandlesShown::OneAnchor`, which shows handles only while one anchor is selected. A
    // lone anchor is drawn with its handles retracted instead; the selection's outline still draws its path.
    if plain.iter().map(|(_, knots)| knots.len()).sum::<usize>() == 1 {
        for knot in out.plain.iter_mut().flat_map(|p| &mut p.subpaths).flat_map(|sp| &mut sp.knots) {
            (knot.in_ctrl, knot.out_ctrl) = (knot.anchor, knot.anchor);
        }
    }
    out.plain_selection.others = by_key(plain);
    out
}

/// `listed` with the lists of a repeated key joined, each key where it first appears: what
/// [`PathSelection::also`] makes of the entries added one at a time, found with one lookup per entry.
fn by_key<K: Copy + Eq + Hash, V>(listed: impl IntoIterator<Item = (K, Vec<V>)>) -> Vec<(K, Vec<V>)> {
    let mut at: HashMap<K, usize> = HashMap::new();
    let mut out: Vec<(K, Vec<V>)> = Vec::new();
    for (key, items) in listed {
        match at.entry(key) {
            Entry::Occupied(seen) => {
                if let Some((_, held)) = out.get_mut(*seen.get()) {
                    held.extend(items);
                }
            }
            Entry::Vacant(new) => {
                new.insert(out.len());
                out.push((key, items));
            }
        }
    }
    out
}

/// Whether Smart Guides › Object Highlighting outlines anything: not while the view moves (`still` false), under Snap
/// to Grid or Pixel Preview, or with Smart Guides, Allow Snapping or the option off.
fn highlights(app: &VectorcraftApp, still: bool) -> bool {
    let (view, prefs) = (&app.ui.view, &app.session.prefs);
    still && prefs.allow_snapping && view.smart_guides && prefs.object_highlighting && !view.snap_to_grid && !view.pixel_preview
}

/// The outline of the object under the pointer at document point `at`, at view `zoom`, for Smart Guides › Object
/// Highlighting:the object a click of the selection tools would pick, unless the click keeps the selection (the
/// object, or with the Selection tool selected art inside it, is selected) or the object has too many points.
/// None while the view moves (`still` false), under Snap to Grid or Pixel Preview, with a tool that is busy or is not
/// a selection tool, and with the preference off. Shared Points, whose click picks no object, marks the edges under the
/// pointer itself. `tool` is the tool whose marks show ([`super::shown_tool`]): while
/// Cmd is held, the selection tool a press borrows.
pub(super) fn hover(app: &VectorcraftApp, st: &DocState, tool: &str, at: Point, zoom: f64, still: bool) -> Option<Hovered> {
    if !highlights(app, still)
        || app.session.tool_busy()
        || tool == vectorcraft_tools::shared::ID
        || !vectorcraft_tools::catalog::is_selection_tool(tool)
    {
        return None;
    }
    let hit = selection_hit_at(app, at, zoom)?;
    let id = if tool == "selection" { hit.top_object(st.isolation) } else { hit.leaf };
    // A Selection tool press on selected art inside `id`, such as a group member picked with Group Selection, keeps
    // the selection and selects nothing new.
    let kept = if tool == "selection" {
        vectorcraft_tools::select::selected_under_in(&st.doc, &st.selection, &hit, id).is_some()
    } else {
        st.selection.contains(id)
    };
    if kept {
        return None;
    }
    outline_of(&app.canvas.hover_outline, st, id, view_hides(app), false)
}

/// The hover outline of `id` in its layer colour, without the members `hides` leaves out, unless it has too many
/// points. `baselines`: that of type has the baseline of every line ([`node_outline_with_baselines`]).
fn outline_of(cache: &HoverOutlineCache, st: &DocState, id: NodeId, hides: ViewHides, baselines: bool) -> Option<Hovered> {
    let key = HoverOutlineKey { doc: (st.uid, st.revision), object: id, templates_hidden: hides.templates, guides_hidden: hides.guides, baselines };
    cache.resolve(key, || {
        st.doc.node(id).filter(|n| !too_many_anchors([*n], hides))?;
        let node = drawn_object(&st.doc, id)?;
        let outline = if baselines { node_outline_with_baselines } else { node_outline };
        Some(Hovered { path: outline(&node, &st.doc.node_boxes(), hides), color: c32(st.doc.layer_color(id)) })
    })
}

/// The hover outline the canvas shows at document point `at` with the keys `held`: none while Space lends the view
/// tools, since a press then pans the view; with the Eyedropper, the object its click there acts on
/// ([`eyedropper_hover`]); with a Type tool, the type its click there edits or the path it sets type in or along
/// ([`type_hover`]); with a selection tool, the object its click picks ([`hover`]); else the object the tool's click
/// snaps to ([`snap_hover`]). With it comes the arrow to the side of the path that type along it takes. `tool`, `zoom` and `still` are as [`hover`] takes them.
pub(super) fn hover_target(
    app: &mut VectorcraftApp,
    tool: &str,
    at: Point,
    held: Mods,
    zoom: f64,
    still: bool,
) -> Option<(Hovered, Option<BezPath>)> {
    if held.space && (held.cmd || !app.session.tool_wants_text()) {
        return None;
    }
    if super::task_bar::TYPE_TOOLS.contains(&tool) {
        return type_hover(app, at, held);
    }
    if tool == "eyedropper" {
        return eyedropper_hover(app, at, held, still).map(|h| (h, None));
    }
    if !vectorcraft_tools::catalog::is_selection_tool(tool) {
        return snap_hover(app, at, held, still).map(|h| (h, None));
    }
    let st = app.session.active()?;
    hover(app, st, tool, at, zoom, still).map(|h| (h, None))
}

/// The baselines of the type a Type tool's click at `at` with `mods` would start to edit, with the frame, path or box
/// that the selection tools outline of it, or else the outline of the path the click would set type in or along, and the
/// arrow to the side that type along it takes ([`vectorcraft_engine::Session::hover_object`]). It shows what the click
/// takes, so it does not depend on Smart Guides, the snapping options or the view being still. None during a press, over
/// the type being edited, and for an object with too many points to outline.
fn type_hover(app: &mut VectorcraftApp, at: Point, mods: Mods) -> Option<(Hovered, Option<BezPath>)> {
    if app.session.tool_busy() {
        return None;
    }
    let info = app.view_info();
    let target = hover_object_at(app, at, mods, info)?;
    let outline = outline_of(&app.canvas.hover_outline, app.session.active()?, target.id, view_hides(app), true)?;
    Some((outline, target.arrow))
}

/// The outline of the object the Eyedropper's click at `at` with `mods` would act on
/// ([`vectorcraft_engine::Session::hover_object`]), for Smart Guides › Object Highlighting: the source of a plain
/// click (locked and template art included), the selected mesh it recolors, with Alt the object that gets the
/// selection's attributes, and with Shift the object the color comes from. A selected object is outlined too, since a
/// click on it still acts on it. None under the conditions [`hover`] names.
pub(super) fn eyedropper_hover(app: &mut VectorcraftApp, at: Point, mods: Mods, still: bool) -> Option<Hovered> {
    if !highlights(app, still) || app.session.tool_busy() {
        return None;
    }
    let info = app.view_info();
    let id = hover_object_at(app, at, mods, info)?.id;
    outline_of(&app.canvas.hover_outline, app.session.active()?, id, view_hides(app), false)
}

/// The outline of the object whose anchor, center or path the click of a transform tool, a drawing tool or the Dimension
/// tool at `at` with `mods` snaps to, or of the path that the Scissors cut there
/// ([`vectorcraft_engine::Session::hover_object`]), for Smart Guides › Object Highlighting, also when it is
/// selected or locked, and while a transform tool's reference point is dragged. The tool answers from its own last snap,
/// so [`HoverObjectKey`] does not apply. None under the conditions [`highlights`] names.
fn snap_hover(app: &mut VectorcraftApp, at: Point, mods: Mods, still: bool) -> Option<Hovered> {
    if !highlights(app, still) {
        return None;
    }
    app.session.active()?;
    let info = app.view_info();
    let id = app.session.hover_object(at, mods, info)?.id;
    outline_of(&app.canvas.hover_outline, app.session.active()?, id, view_hides(app), false)
}

/// What a tool's hover object depends on: the tool, the point, the keys held, the document as it is, the selection and
/// isolation, the tool's options (an armed pick), the paint defaults and the selected gradient stop, the selection
/// tolerance, Object Selection and Type Object Selection by Path Only, Eyedropper Options (the raster sample size),
/// whether guides show and are locked, and the view's zoom and Outline mode: everything the tool's context gives a click
/// that can change what it acts on.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverObjectKey {
    tool: &'static str,
    at: Point,
    mods: Mods,
    doc: (u64, u64),
    /// The stroke trimming key for hit testing and color sampling.
    trim: u64,
    selection: vectorcraft_doc::Selection,
    isolation: Option<NodeId>,
    options: serde_json::Value,
    paint: vectorcraft_tools::PaintDefaults,
    fill_active: bool,
    stop: Option<usize>,
    tolerance: f64,
    path_only: (bool, bool),
    painted_live_art_only: bool,
    eyedropper: vectorcraft_engine::EyedropperOptions,
    guides: (bool, bool),
    zoom: f64,
    outline: bool,
}

/// [`vectorcraft_engine::Session::hover_object`] at `at`, found again only when its [`HoverObjectKey`] changes: over
/// an image, or with Shift held, the Eyedropper samples a color to find it, and a Type tool looks for the nearest point
/// of the path. The cached key is compared field by field, the cheap fields first, and the key is copied only when it
/// changed.
fn hover_object_at(app: &mut VectorcraftApp, at: Point, mods: Mods, view: ViewInfo) -> Option<HoverTarget> {
    let st = app.session.active()?;
    let s = &app.session;
    let trim = vectorcraft_render::effects::stroke::trim_key();
    let cached = app.canvas.hover_object.as_ref().filter(|(k, _)| {
        let HoverObjectKey {
            tool,
            at: k_at,
            mods: k_mods,
            doc,
            trim: k_trim,
            selection,
            isolation,
            options,
            paint,
            fill_active,
            stop,
            tolerance,
            path_only,
            painted_live_art_only,
            eyedropper,
            guides,
            zoom,
            outline,
        } = k;
        *k_at == at
            && *tool == s.tool_id()
            && *k_mods == mods
            && *doc == (st.uid, st.revision)
            && *k_trim == trim
            && *isolation == st.isolation
            && *fill_active == s.fill_active
            && *stop == s.shown_stop()
            && *tolerance == s.prefs.selection_tolerance
            && *path_only == (s.prefs.object_selection_by_path_only, s.prefs.type_selection_by_path_only)
            && *painted_live_art_only == s.prefs.select_blends_and_envelopes_by_art
            && *eyedropper == s.prefs.eyedropper
            && *guides == (view.guides, s.guides_locked())
            && *zoom == view.zoom
            && *outline == view.outline
            && *selection == st.selection
            && *paint == s.paint
            && *options == s.tool_options()
    });
    if let Some((_, target)) = cached {
        return target.clone();
    }
    let key = HoverObjectKey {
        tool: app.session.tool_id(),
        at,
        mods,
        doc: (st.uid, st.revision),
        trim,
        selection: st.selection.clone(),
        isolation: st.isolation,
        options: app.session.tool_options(),
        paint: app.session.paint.clone(),
        fill_active: app.session.fill_active,
        stop: app.session.shown_stop(),
        tolerance: app.session.prefs.selection_tolerance,
        path_only: (app.session.prefs.object_selection_by_path_only, app.session.prefs.type_selection_by_path_only),
        painted_live_art_only: app.session.prefs.select_blends_and_envelopes_by_art,
        eyedropper: app.session.prefs.eyedropper,
        guides: (view.guides, app.session.guides_locked()),
        zoom: view.zoom,
        outline: view.outline,
    };
    #[cfg(test)]
    tests::HOVERS_FOUND.with(|found| found.set(found.get() + 1));
    let target = app.session.hover_object(at, mods, view);
    app.canvas.hover_object = Some((key, target.clone()));
    target
}

/// The dots of the selection: point type's origin, the centre of each object that shows it, and the key anchor.
pub(super) fn dots(app: &VectorcraftApp, st: &DocState) -> Dots {
    let mut out = Dots { grow: grow(&app.session.prefs), ..Dots::default() };
    if hidden(app, st) || too_big(app, st) {
        return out;
    }
    let boxes = st.doc.node_boxes();
    for id in &st.selection.objects {
        let Some(node) = drawn_object(&st.doc, *id) else { continue };
        let color = c32(st.doc.layer_color(*id));
        if node.shows_center()
            && let Some(c) = node.center_point_with(boxes.of(&node))
        {
            out.centers.push((c, color));
        }
        if let NodeKind::Text(tx) = &node.kind
            && matches!(tx.kind, vectorcraft_doc::TextKind::Point)
        {
            out.origins.push((tx.xf * Point::ZERO, color));
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &node.kind
            && let symbols = boxes.of(&node)
            && symbols.symbol(symbol).is_some()
            && let Some(at) = st.doc.instance_registration_point(&node, symbols)
        {
            out.registrations.push((at, Color32::BLACK));
        }
    }
    if let Some((id, (si, ai))) = st.selection.key_anchor
        && let Some(node) = drawn_object(&st.doc, id)
        && let Some(anchor) = node.path_data().and_then(|path| path.subpaths.get(si)?.anchors.get(ai))
    {
        out.key_anchor = Some((anchor.p, c32(st.doc.layer_color(id))));
    }
    out
}

/// The anchors that get a ring with Selection & Anchor Display › Mark the First Anchor of Selected Paths on: the first
/// anchor of each subpath of the selected paths, those in selected groups and compound paths included. The subpath that a
/// tool draws on from one of its ends (`continued`), selected or not, has the ring at its other end instead. None during
/// Halftone Preview, and none for a selection that shows only its bounds ([`too_big`]).
fn path_starts(app: &VectorcraftApp, st: &DocState, continued: Option<ContinuedEnd>) -> Vec<Point> {
    let mut out = vec![];
    if !app.session.prefs.mark_path_start || hidden(app, st) || too_big(app, st) {
        return out;
    }
    let hides = view_hides(app);
    let mut marked: HashSet<NodeId> = HashSet::new();
    for id in &st.selection.objects {
        let Some(node) = drawn_object(&st.doc, *id) else { continue };
        walk_drawn(&node, hides, &mut |n| {
            let NodeKind::Path { path, .. } = &n.kind else { return };
            // A path can be selected beside the group it is in.
            if !marked.insert(n.id) {
                return;
            }
            let drawn_on = continued.filter(|end| end.path == n.id).map(|end| end.subpath);
            let others = path.subpaths.iter().enumerate().filter(|(si, _)| Some(*si) != drawn_on);
            out.extend(others.filter_map(|(_, sp)| sp.anchors.first()).map(|anchor| anchor.p));
        });
    }
    out.extend(continued.map(|end| end.other));
    out
}

/// The rings around `starts` that reach into `rect`, `grow` points bigger than at the default anchor size when that is
/// positive. None when there are more than [`MAX_START_RINGS`].
fn start_rings(starts: &[Point], view: &CanvasView, rect: Rect, grow: f32) -> Vec<Shape> {
    let radius = START_RING_RADIUS + grow.max(0.0);
    let outer = radius + START_RING_LINES[0].0 / 2.0;
    let shown: Vec<_> =
        starts.iter().map(|at| view.to_screen(*at)).filter(|at| rect.distance_sq_to_pos(*at) <= outer * outer).take(MAX_START_RINGS + 1).collect();
    if shown.len() > MAX_START_RINGS {
        return vec![];
    }
    shown.into_iter().flat_map(|at| START_RING_LINES.map(|(width, color)| Shape::circle_stroke(at, radius, Stroke::new(width, color)))).collect()
}

/// The base square size and key anchor stroke for [`SelectionDots`].
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
struct DotsStyle {
    #[style(metrics)]
    metrics: Metrics,
    /// The side of a selected anchor's square.
    side: f32,
    /// The width of the key anchor's frame.
    heavy: f32,
}

fn selection_dot_side(handle_side: f32, grow: f32) -> f32 {
    handle_side + grow
}

/// The dots of the selection, painted over the canvas: no pointer, key or accessibility node.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct SelectionDots<'a> {
    #[common]
    common: Common,
    dots: &'a Dots,
    registrations_visible: bool,
}

impl Component for SelectionDots<'_> {
    const ROLE: Role = Role::GRAPHICS_OBJECT;
    const ALT_ROLES: &'static [Role] = &[Role::None];
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const OVERLAYS: bool = false;
    type Style = DotsStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: SelectionDotsStyleKey) -> DotsStyle {
        DotsStyle { metrics: Metrics::new(), side: cx.tokens.size.handle.sm, heavy: cx.tokens.stroke.heavy }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> egui::Vec2 {
        egui::Vec2::ZERO
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let (view, dots, style) = (space.view, self.dots, &cx.style);
        let painter = ui.content_painter(cx);
        let square = |at: Point, side: f32| Rect::from_center_size(view.to_screen(at), vec2(side, side));
        let side = selection_dot_side(style.side, dots.grow);
        // Under the other dots, so that a center point or the key anchor's frame stays whole.
        painter.painter.extend(start_rings(&dots.starts, &view, cx.rect, dots.grow));
        for &(at, color) in &dots.centers {
            painter.painter.add(Shape::rect_filled(square(at, side), 0.0, color));
        }
        for &(at, color) in &dots.origins {
            painter.painter.add(Shape::circle_filled(view.to_screen(at), ORIGIN_RADIUS, color));
        }
        // Symbol registration marks are upright, eight screen points across.
        if self.registrations_visible {
            for &(at, color) in &dots.registrations {
                for shape in registration_shapes(view.to_screen(at), 4.0, color) {
                    painter.painter.add(shape);
                }
            }
        }
        // The key anchor: a filled square bigger than the other anchors, in a frame as thick as a key object's outline.
        if let Some((at, color)) = dots.key_anchor {
            let key = side + KEY_ANCHOR_GROW;
            painter.painter.add(Shape::rect_filled(square(at, key), 0.0, color));
            let frame = square(at, key + 2.0 * KEY_ANCHOR_GAP);
            painter.painter.add(Shape::rect_stroke(frame, 0.0, Stroke::new(style.heavy, color), StrokeKind::Outside));
        }
    }

    fn access(&self, access: &mut Access, _: &Cx<'_, Self>) {
        access.role(Role::None);
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

// TEMPORARY: craft-libs#4900 and craft-libs#4928. `BezierOverlay` at the pinned craft-libs lays out its scene and
// flattens and strokes every outline on every paint, and the canvas cloned the paths for it each frame, so a large
// selection stalled every frame. `AnchorMarks` draws what the overlay draws under `BezierTool::Anchors`, from the
// kept marks, and keeps it as one mesh while the marks, the view and the look stay the same. When the craft-libs pin
// includes both pull requests, remove `AnchorMarks` and this section and go back to
// `BezierOverlay::display(...).revision(marks.key)`. `AnchorMarks` sizes the direction handles' ends with the anchors
// and fills Solid and Large ends with the path's color ([`handle_end_side`], [`handle_end_fill`]), which the overlay at
// the pinned craft-libs does not; check that the overlay does the same (craft-libs#3870) before going back to it.
// Halos measure from the painted outer edge: inside square strokes and outside circle strokes.

/// The marks' look, resolved from the theme: the colors and widths `BezierOverlay` paints anchors, handles and
/// outlines with.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
struct AnchorMarksStyle {
    #[style(metrics)]
    metrics: Metrics,
    /// The outline of a path without a color of its own, and the fill of a selected anchor.
    line: craft::ui::style::StyleColor,
    /// The fill of a hollow anchor and of a Hollow handle's end, per state.
    fill: craft::ui::style::Stateful<craft::ui::style::StyleColor>,
    /// The edge of an anchor or a handle's end, for a path without a color of its own.
    edge: craft::ui::style::StyleColor,
    /// The ring just outside an anchor's or a handle end's edge.
    halo: craft::ui::style::StyleColor,
    /// The width of that ring.
    halo_width: f32,
    /// An anchor's side when the Path Options give no anchor size, and the theme's small handle end.
    anchor: f32,
    /// The theme's large handle end: Large handle ends are bigger than the anchors as this is than `anchor`
    /// ([`handle_end_side`]).
    large: f32,
    thin: f32,
    medium: f32,
    thick: f32,
    /// How far outside the canvas an anchor or a handle's end is still drawn.
    reach: f32,
}

/// [`AnchorMarksStyle`] for one paint, with the fill resolved: what the kept mesh is built from besides the marks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MarkLook {
    line: Color32,
    fill: Color32,
    edge: Color32,
    halo: Color32,
    halo_width: f32,
    anchor: f32,
    large: f32,
    thin: f32,
    medium: f32,
    thick: f32,
    reach: f32,
}

/// Everything the kept mesh of the anchor marks depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MeshKey {
    /// [`marks_key`] of the marks.
    marks: u64,
    view: CanvasView,
    rect: Rect,
    clip: Rect,
    pixels_per_point: f32,
    options: egui::epaint::TessellationOptions,
    look: MarkLook,
    /// [`Joins`] of the paint, or none under a fade.
    joins: Option<Joins>,
}

/// When a mark's fill and its edge are one shape, as `BezierOverlay`'s kept mesh joins them: the edge is opaque and
/// wider than `thin_line`, the widest stroke egui tessellates as a translucent ridge (0.9 of the feathering, in points).
/// Under a fade (a painter opacity below 1) the overlay keeps them two shapes, so the fill shows through the edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Joins {
    thin_line: f32,
}

impl Joins {
    /// The joins of a painter at `opacity` with `options` at `pixels_per_point`.
    fn of(opacity: f32, options: &egui::epaint::TessellationOptions, pixels_per_point: f32) -> Option<Self> {
        let thin_line = if options.feathering { 0.9 * (options.feathering_size_in_pixels * (1.0 / pixels_per_point)) } else { 0.0 };
        (opacity >= 1.0).then_some(Self { thin_line })
    }

    /// Whether a fill and then `edge` around the same square or circle are one shape.
    fn join(joins: Option<Self>, edge: Stroke) -> bool {
        joins.is_some_and(|joins| edge.color.is_opaque() && edge.width > joins.thin_line)
    }
}

/// The anchor marks tessellated as one mesh, and what they were tessellated from.
pub(crate) struct KeptMesh {
    key: MeshKey,
    mesh: Arc<egui::Mesh>,
    /// How far the marks moved on screen since they were tessellated, in physical pixels, unrounded
    /// ([`KeptMesh::translate`]). The mesh moved by this distance rounded.
    moved: [f64; 2],
}

/// How far from a whole number of physical pixels the marks' move since they were tessellated may be on screen, and
/// still count as whole: rounding noise of the screen position, well under what the tessellator's `f32` positions hold.
const PIXEL_SLACK: f64 = 1e-6;

impl KeptMesh {
    /// Moves the mesh by `by` in the document when tessellating the moved marks would give the same mesh moved, and
    /// returns whether it did. `points` are the marks' anchors and direction handles before the move ([`knot_points`]),
    /// and `options` the Path Options they are drawn with. The mesh moves when the marks' whole move since they were
    /// tessellated is a whole number of physical pixels on screen, and when every point's `f32` screen position moves
    /// by this move's whole pixels too, within the `f32` rounding of the two positions. Every square [`mark_shapes`]
    /// could draw at a point, at the anchor side and at the handle side and the halo squares under them, must take the same way through the tessellator
    /// before and after the move (its edge drawn as a fill or not) and have each edge round to pixels as the tessellator
    /// rounds it, moved by the same whole pixels; a square thin enough for the tessellator to draw as a line is
    /// tessellated again. Within that, the moved mesh differs from a new tessellation only by the `f32` rounding of
    /// the positions, a small fraction of a pixel. It also needs every point inside the canvas before and after the
    /// move, so the marks are drawn near and inside the clip on both sides and no anchor, handle or outline is left out
    /// or culled.
    fn translate(&mut self, by: Vec2, points: impl IntoIterator<Item = Point>, options: &PathOptionsSettings) -> bool {
        let key = &self.key;
        let ppp = f64::from(key.pixels_per_point);
        let view = key.view.affine();
        let shift = (view * (Point::ZERO + by)) - (view * Point::ZERO);
        let moved = [self.moved[0] + shift.x * ppp, self.moved[1] + shift.y * ppp];
        if moved.iter().any(|p| !p.is_finite() || (p - p.round()).abs() > PIXEL_SLACK) {
            return false;
        }
        // This move in whole physical pixels.
        let pixels = [moved[0].round() - self.moved[0].round(), moved[1].round() - self.moved[1].round()];
        let area = key.rect.expand(key.look.reach).intersect(key.clip);
        // `CanvasView::to_screen` with the affine computed once.
        let screen = |p: Point| {
            let s = view * p;
            egui::pos2(s.x as f32, s.y as f32)
        };
        // Each `f32` position is within half its unit in the last place of the exact screen position, so a move of
        // whole pixels shows up to the sum of those two half units off on screen.
        let whole = |from: f32, to: f32, px: f64| {
            let rounding = f64::from(f32::EPSILON) * f64::from(from.abs().max(to.abs())) * ppp;
            ((f64::from(to) - f64::from(from)) * ppp - px).abs() <= rounding + PIXEL_SLACK
        };
        // The tessellator's `f32` rounding of an edge to pixels (`GuiRounding::round_to_pixels`), in whole pixels.
        let ppp_f32 = key.pixels_per_point;
        let snapped = |edge: f32| f64::from((edge * ppp_f32).round());
        let lands = |from: f32, to: f32, px: f64| snapped(to) - snapped(from) == px;
        let [anchor, handle] = mark_sides(options, &key.look);
        // The marks' squares, then the halo squares under them.
        let sides = [anchor, handle, halo_side(anchor, false, &key.look), halo_side(handle, false, &key.look)];
        // Below this side the tessellator draws a filled square as a line, which it rounds other ways.
        let feathering = if key.options.feathering { key.options.feathering_size_in_pixels / ppp_f32 } else { 0.0 };
        if sides.iter().any(|side| *side <= 2.0 * feathering) {
            return false;
        }
        // At or below this width or height the tessellator draws a square's edge, `edge` wide and inside the
        // square, as a fill of the whole square.
        let covers = |r: &Rect, edge: f32| r.size().min_elem() <= 2.0 * edge + 0.5 * feathering;
        for p in points {
            let (from, to) = (screen(p), screen(p + by));
            if !(area.contains(from) && area.contains(to) && whole(from.x, to.x, pixels[0]) && whole(from.y, to.y, pixels[1])) {
                return false;
            }
            for side in sides {
                let edge = mark_edge_width(side, &key.look);
                let (a, b) = (Rect::from_center_size(from, egui::Vec2::splat(side)), Rect::from_center_size(to, egui::Vec2::splat(side)));
                // The tessellator tests the built square's `f32` width and height, which can come out below `side` and
                // differ before and after the move by their rounding.
                if covers(&a, edge) != covers(&b, edge)
                    || [a, b].iter().any(|r| r.width() <= 2.0 * feathering || r.height() <= 2.0 * feathering)
                    || !(lands(a.min.x, b.min.x, pixels[0])
                        && lands(a.max.x, b.max.x, pixels[0])
                        && lands(a.min.y, b.min.y, pixels[1])
                        && lands(a.max.y, b.max.y, pixels[1]))
                {
                    return false;
                }
            }
        }
        let offset = vec2((pixels[0] / ppp) as f32, (pixels[1] / ppp) as f32);
        self.moved = moved;
        Arc::make_mut(&mut self.mesh).translate(offset);
        true
    }
}

/// Every anchor and direction handle of `anchors`, in document units. The outlines lie inside the hull of these
/// points, as a curve lies inside the hull of its points.
fn knot_points(anchors: &Anchors) -> impl Iterator<Item = Point> + '_ {
    anchors
        .paths
        .iter()
        .chain(&anchors.plain)
        .flat_map(|p| &p.subpaths)
        .flat_map(|sp| &sp.knots)
        .flat_map(|knot| [knot.anchor, knot.in_ctrl, knot.out_ctrl])
}

/// One set of anchors as `BezierOverlay` took it: the paths, which anchors are selected and how they show.
struct MarkSet<'a> {
    paths: &'a [EditPath],
    selection: &'a PathSelection,
    /// The selected segments of `paths`, or `None` in a set that marks no segment.
    segments: Option<&'a SelectedSegments>,
    handles: HandlesShown,
    /// Whether `segments` show their handles.
    segment_handles: bool,
    /// Whether more than one point is selected, for `HandlesShown::OneAnchor`.
    several: bool,
    shown: AnchorsShown,
    segment_mark: SegmentMark,
    options: &'a PathOptionsSettings,
}

/// The two sets the canvas shows: the paths whose handles the tools drag, then the paths whose anchors show selected
/// without handles.
fn mark_sets(anchors: &Anchors) -> [MarkSet<'_>; 2] {
    [
        MarkSet {
            paths: &anchors.paths,
            selection: &anchors.selection,
            segments: Some(&anchors.segments),
            handles: anchors.handles,
            segment_handles: anchors.segment_handles,
            several: anchors.several,
            shown: anchors.shown,
            segment_mark: anchors.segment_mark,
            options: &anchors.options,
        },
        MarkSet {
            paths: &anchors.plain,
            selection: &anchors.plain_selection,
            segments: None,
            handles: HandlesShown::OneAnchor,
            segment_handles: false,
            several: anchors.plain_selection.selected_len() > 1,
            shown: anchors.shown,
            segment_mark: SegmentMark::default(),
            options: &anchors.options,
        },
    ]
}

/// The anchors, handles and outlines of the selection, painted over the canvas as one kept mesh: no pointer, key or
/// accessibility node, as `BezierOverlay` under `BezierTool::Anchors` has none.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct AnchorMarks<'a> {
    #[common]
    common: Common,
    anchors: &'a Anchors,
    /// [`marks_key`] of `anchors`.
    key: u64,
    kept: &'a std::cell::RefCell<Option<KeptMesh>>,
}

impl Component for AnchorMarks<'_> {
    const ROLE: Role = Role::GRAPHICS_OBJECT;
    const ALT_ROLES: &'static [Role] = &[Role::None];
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const OVERLAYS: bool = false;
    type Style = AnchorMarksStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: AnchorMarksStyleKey) -> AnchorMarksStyle {
        let tokens = cx.tokens;
        let handle = cx.handle();
        AnchorMarksStyle {
            metrics: Metrics::new(),
            line: cx.color(tokens.color.overlay.line),
            fill: handle.fill,
            edge: handle.stroke,
            halo: cx.color(tokens.color.overlay.halo),
            halo_width: tokens.stroke.thin,
            anchor: tokens.size.handle.sm,
            large: handle.side,
            thin: tokens.stroke.thin,
            medium: tokens.stroke.medium,
            thick: tokens.stroke.thick,
            reach: tokens.size.hit.target,
        }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> egui::Vec2 {
        egui::Vec2::ZERO
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let style = &cx.style;
        let look = MarkLook {
            line: style.line.egui(),
            fill: cx.resolve(&style.fill).egui(),
            edge: style.edge.egui(),
            halo: style.halo.egui(),
            halo_width: style.halo_width,
            anchor: style.anchor,
            large: style.large,
            thin: style.thin,
            medium: style.medium,
            thick: style.thick,
            reach: style.reach,
        };
        let painter = ui.content_painter(cx);
        let (pixels_per_point, options) = (painter.pixels_per_point(), painter.painter.ctx().tessellation_options(|options| *options));
        let key = MeshKey {
            marks: self.key,
            view: space.view,
            rect: cx.rect,
            clip: painter.painter.clip_rect(),
            pixels_per_point,
            options,
            look,
            joins: Joins::of(painter.painter.opacity(), &options, pixels_per_point),
        };
        let shapes = || {
            let mut shapes = Vec::new();
            for set in mark_sets(self.anchors) {
                mark_shapes(&mut shapes, &set, &space.view, cx.rect, &look, key.joins);
            }
            shapes
        };
        #[cfg(test)]
        if tests::RAW_MARKS.with(std::cell::Cell::get) {
            painter.painter.extend(shapes());
            return;
        }
        let mut kept = self.kept.borrow_mut();
        let mesh = match kept.as_ref().filter(|kept| kept.key == key) {
            Some(kept) => Arc::clone(&kept.mesh),
            None => {
                let shapes = shapes();
                let mesh = Arc::new(tessellate(shapes, key.pixels_per_point, key.options, key.clip));
                *kept = Some(KeptMesh { key, mesh: Arc::clone(&mesh), moved: [0.0; 2] });
                mesh
            }
        };
        if !mesh.is_empty() {
            painter.painter.add(Shape::Mesh(mesh));
        }
    }

    fn access(&self, access: &mut Access, _: &Cx<'_, Self>) {
        access.role(Role::None);
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// `shapes` as one mesh, tessellated as the frame would tessellate them, except that a small filled circle is a
/// polygon rather than a disc from the font atlas, so a later change to the atlas cannot leave the mesh wrong.
pub(super) fn tessellate(shapes: Vec<Shape>, pixels_per_point: f32, options: egui::epaint::TessellationOptions, clip: Rect) -> egui::Mesh {
    #[cfg(test)]
    tests::MESHES_BUILT.with(|built| built.set(built.get() + 1));
    let mut tessellator = egui::epaint::Tessellator::new(pixels_per_point, options, [1, 1], Vec::new());
    tessellator.set_clip_rect(clip);
    let mut mesh = egui::Mesh::default();
    for shape in shapes {
        tessellator.tessellate_shape(shape, &mut mesh);
    }
    mesh
}

/// Shows the selection's anchors, handles and outlines from `marks`.
fn paint_anchor_marks(ui: &mut egui::Ui, rect: Rect, marks: &SelectionMarks) {
    let anchors = &marks.anchors;
    if anchors.paths.is_empty() && anchors.plain.is_empty() {
        return;
    }
    #[cfg(test)]
    if tests::OVERLAY_MARKS.with(std::cell::Cell::get) {
        tests::paint_with_overlay(ui, rect, anchors);
        return;
    }
    AnchorMarks { common: Common::new(), anchors, key: marks.key, kept: &marks.mesh }.label("Anchors").show_at(ui, rect);
}

/// The fill of an anchor or a handle's end.
#[derive(Clone, Copy)]
enum MarkFill {
    /// The look's fill.
    Look,
    /// The path's color, or the look's line without one: a selected anchor.
    Path,
}

/// Edge stroke width for a mark of `side` pt: keeps `look.thin` at Size 2+ (`>= 3.0 pt`), and
/// narrows proportionally on compact Size 1 marks (`< 3.0 pt`) so an inside stroke never covers
/// the entire interior fill, keeping selected and unselected anchors distinguishable.
fn mark_edge_width(side: f32, look: &MarkLook) -> f32 {
    if side < 3.0 { look.thin.min((side * 0.25).max(0.25)) } else { look.thin }
}

/// The side of an anchor's mark, then of a direction handle's end, under `options`.
fn mark_sides(options: &PathOptionsSettings, look: &MarkLook) -> [f32; 2] {
    let anchor = options.anchor_size.unwrap_or(look.anchor);
    [anchor, handle_end_side(options.handles, anchor, look.anchor, look.large)]
}

/// The halo extends from the mark's outer edge: square strokes are inside, circle strokes outside.
fn halo_side(side: f32, circle: bool, look: &MarkLook) -> f32 {
    side + if circle { 2.0 * mark_edge_width(side, look) } else { 0.0 } + 2.0 * look.halo_width
}

/// The side of a direction handle's end beside anchors `anchor` wide, so that Selection & Anchor Display › Size sizes
/// the handle ends with the anchors: the anchor's side, or with Large handles the anchor's side grown as the theme's
/// large handle end (`large`) is to its small one (`small`). A theme whose small handle end is not above 0 gives Large
/// ends the anchor's side. The canvas's anchor marks and the tools' marks both size their handle ends here.
pub(super) fn handle_end_side(style: HandleStyle, anchor: f32, small: f32, large: f32) -> f32 {
    if style == HandleStyle::Large && small > 0.0 { anchor * large / small } else { anchor }
}

/// The fill of a direction handle's end under `style`: the look's fill (white) with Hollow handles, else the path's
/// color, as Solid and Large handle ends are solid dots.
fn handle_end_fill(style: HandleStyle) -> MarkFill {
    if style == HandleStyle::Hollow { MarkFill::Look } else { MarkFill::Path }
}

/// The egui shapes `BezierOverlay` paints for `set` under `BezierTool::Anchors`, in its order, except that the handle
/// ends are sized with the anchors ([`handle_end_side`]) and Solid and Large ends are filled with the path's color
/// ([`handle_end_fill`]), every selected segment is marked and shows its own handles ([`handles_of`]), and
/// every handle whose line reaches near `rect` is drawn: visible outlines, the selected segments near `rect`, then
/// of the anchors near `rect` and the handles that reach near it: every handle's line, then every handle's end, then
/// every anchor. Each anchor and handle end paints over a ring in the halo color just outside its edge, and its fill
/// and edge are one shape under `joins`.
fn mark_shapes(out: &mut Vec<Shape>, set: &MarkSet<'_>, view: &CanvasView, rect: Rect, look: &MarkLook, joins: Option<Joins>) {
    let options = set.options;
    let option_color = options.color.map(|[r, g, b]| Color32::from(Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)));
    let path_color = |path: &EditPath| path.color.map(Color32::from);
    let [anchor_side, handle_side] = mark_sides(options, look);
    let circles = set.shown == AnchorsShown::Curvature;
    // SelectionOutline normally paints the paths separately. The marks pass still paints the selected segments.
    let draw_outlines = !options.thickness.is_some_and(|thickness| thickness <= 0.0);
    let line = |out: &mut Vec<Shape>, points: Vec<egui::Pos2>, closed: bool, segment: bool, color: Option<Color32>| {
        let named = if segment { look.thick } else { look.medium };
        let ink = color.unwrap_or(look.line);
        match options.thickness {
            Some(thickness) => {
                if segment {
                    // Without a line of its own the path gets the segment's alone.
                    if thickness > 0.0 {
                        stroke_line(out, points.clone(), closed, Stroke::new(thickness, ink));
                    }
                    stroke_line(out, points, closed, Stroke::new(named, ink));
                } else {
                    stroke_line(out, points, closed, Stroke::new(thickness, ink));
                }
            }
            None => stroke_line(out, points, closed, Stroke::new(named, ink)),
        }
    };
    // A segment whose points' hull lies outside this draws nothing on `rect`, however wide its line.
    let line_reaches = rect.expand(look.reach.max(look.thick).max(options.thickness.unwrap_or(0.0)));
    for path in set.paths {
        let color = path.color.map(Color32::from).or(option_color);
        if draw_outlines {
            for sub in &path.subpaths {
                for (points, closed) in path_runs(view, &sub.bez_path()) {
                    line(out, points, closed, false, color);
                }
            }
        }
        if set.segment_mark != SegmentMark::Line {
            continue;
        }
        for s in picked_segments(set.segments, path.key) {
            let Some(curve) = path.subpaths.get(s.subpath).and_then(|sub| sub.segment(s.knot)) else { continue };
            let hull = [curve.p0, curve.p1, curve.p2, curve.p3].map(|p| view.to_screen(p));
            if !Rect::from_points(&hull).intersects(line_reaches) {
                continue;
            }
            let mut segment = BezPath::new();
            segment.move_to(curve.p0);
            segment.curve_to(curve.p1, curve.p2, curve.p3);
            for (points, closed) in path_runs(view, &segment) {
                line(out, points, closed, true, color);
            }
        }
    }
    let total: usize = set.paths.iter().map(EditPath::anchor_count).sum();
    if set.shown == AnchorsShown::Hidden || total > MAX_ANCHORS {
        return;
    }
    let mark = |out: &mut Vec<Shape>, at: egui::Pos2, side: f32, circle: bool, fill: MarkFill, color: Option<Color32>| {
        let fill = match fill {
            MarkFill::Look => look.fill,
            MarkFill::Path => color.unwrap_or(look.line),
        };
        let edge = Stroke::new(mark_edge_width(side, look), color.unwrap_or(look.edge));
        let shape = |side: f32, fill: Color32, stroke: Stroke| {
            if circle {
                Shape::Circle(egui::epaint::CircleShape { center: at, radius: side / 2.0, fill, stroke })
            } else {
                Shape::Rect(egui::epaint::RectShape::new(Rect::from_center_size(at, egui::Vec2::splat(side)), 0.0, fill, stroke, StrokeKind::Inside))
            }
        };
        // The halo ring under the mark, just outside its edge.
        out.push(shape(halo_side(side, circle, look), look.halo, Stroke::NONE));
        let shape = |fill: Color32, stroke: Stroke| shape(side, fill, stroke);
        if Joins::join(joins, edge) {
            out.push(shape(fill, edge));
        } else {
            out.push(shape(fill, Stroke::NONE));
            out.push(shape(Color32::TRANSPARENT, edge));
        }
    };
    // The handles' lines, the handles' ends and the anchors, painted in that order.
    let (mut lines, mut ends, mut anchors) = (Vec::new(), Vec::new(), Vec::new());
    // A direction handle: its line from the anchor and its end.
    let handle = |lines: &mut Vec<Shape>, ends: &mut Vec<Shape>, path: &EditPath, knot: KnotRef, end: egui::Pos2| {
        let color = path_color(path);
        if let Some(knot) = path.knot(knot) {
            lines.push(Shape::line(vec![view.to_screen(knot.anchor), end], Stroke::new(look.thin, color.unwrap_or(look.line))));
        }
        mark(ends, end, handle_side, true, handle_end_fill(options.handles), color);
    };
    let selected = Selected::of(set.selection);
    let near = rect.expand(look.reach);
    // A handle end is near `rect` within the reach, or within its half side, edge, halo and one point for its feathered
    // edge when that is further.
    let ends_near = rect.expand(look.reach.max(handle_side / 2.0 + look.thin + look.halo_width + 1.0));
    // A handle is drawn when its end is near `rect`, or when its line from the anchor may cross it.
    let reaches = |path: &EditPath, knot: KnotRef, end: egui::Pos2| {
        ends_near.contains(end) || path.knot(knot).is_some_and(|k| Rect::from_two_pos(view.to_screen(k.anchor), end).intersects(ends_near))
    };
    let shown = if circles { Vec::new() } else { shown_handles(set, &selected, view) };
    let mut handles = shown.iter().peekable();
    for (at, path) in set.paths.iter().enumerate() {
        for knot_ref in path.knot_refs() {
            let Some(knot) = path.knot(knot_ref) else { continue };
            let anchor = view.to_screen(knot.anchor);
            if near.contains(anchor) && set.selection.shows(path.key, knot_ref.subpath) {
                let fill = if selected.draws_selected(path.key, knot_ref) { MarkFill::Path } else { MarkFill::Look };
                mark(&mut anchors, anchor, anchor_side, circles, fill, path_color(path));
            }
            while let Some(&(_, _, end)) = handles.next_if(|(p, k, _)| *p == at && *k == knot_ref) {
                if reaches(path, knot_ref, end) {
                    handle(&mut lines, &mut ends, path, knot_ref, end);
                }
            }
        }
    }
    if circles || set.handles == HandlesShown::All {
        out.extend(lines.into_iter().chain(ends).chain(anchors));
        return;
    }
    // The handles of anchors selected in paths other than the edited one, which `HandlesShown::All` has drawn already.
    for path in set.paths {
        if matches!(set.handles, HandlesShown::All) || set.selection.path == Some(path.key) || !selected.listed.contains(&path.key) {
            continue;
        }
        let own = PathSelection::new(Some(path.key), Vec::new(), None);
        let listed = |key: u64, knot: KnotRef| selected.others.contains(&(key, knot));
        for (_, knot, end) in handles_of(std::slice::from_ref(path), &own, None, listed, set.several, set.handles, view) {
            if reaches(path, knot, end) {
                handle(&mut lines, &mut ends, path, knot, end);
            }
        }
    }
    out.extend(lines.into_iter().chain(ends).chain(anchors));
}

/// Strokes the run `points`, closed or open, on its centre line. A closed run with a corner sharper than the miter
/// limit is stroked open, as `BezierOverlay` strokes it ([`line_run`]), so the corner draws no spike.
fn stroke_line(out: &mut Vec<Shape>, points: Vec<egui::Pos2>, closed: bool, stroke: Stroke) {
    let (points, closed) = line_run(points, closed);
    if closed {
        if stroke.is_empty() {
            return;
        }
        let mut line = egui::epaint::PathStroke::from(stroke);
        line.kind = StrokeKind::Middle;
        out.push(Shape::closed_line(points, line));
    } else {
        out.push(Shape::line(points, stroke));
    }
}

/// The anchors a [`PathSelection`] selects, gathered into sets once.
struct Selected {
    path: Option<u64>,
    anchors: HashSet<KnotRef>,
    others: HashSet<(u64, KnotRef)>,
    listed: HashSet<u64>,
}

impl Selected {
    fn of(sel: &PathSelection) -> Self {
        Self {
            path: sel.path,
            anchors: sel.anchors.iter().copied().collect(),
            others: sel.others.iter().flat_map(|(key, knots)| knots.iter().map(|knot| (*key, *knot))).collect(),
            listed: sel.others.iter().map(|(key, _)| *key).collect(),
        }
    }

    /// Whether `knot` of `path` is a selected anchor of the edited path.
    fn has_anchor(&self, path: u64, knot: KnotRef) -> bool {
        self.path == Some(path) && self.anchors.contains(&knot)
    }

    /// Whether `knot` of `path` draws selected.
    fn draws_selected(&self, path: u64, knot: KnotRef) -> bool {
        self.has_anchor(path, knot) || self.others.contains(&(path, knot))
    }
}

/// The selected segments of the path keyed `path`.
fn picked_segments(segments: Option<&SelectedSegments>, path: u64) -> &[KnotRef] {
    segments.and_then(|all| all.get(&path)).map_or(&[], Vec::as_slice)
}

/// The handles that show for `set`, in path order, in then out: each path's index, the knot and the end on screen.
fn shown_handles(set: &MarkSet<'_>, selected: &Selected, view: &CanvasView) -> Vec<(usize, KnotRef, egui::Pos2)> {
    let has_anchor = |path, knot| selected.has_anchor(path, knot);
    let segments = set.segments.filter(|_| set.segment_handles);
    handles_of(set.paths, set.selection, segments, has_anchor, set.several, set.handles, view)
}

/// The handles that show, with `segments` the selected segments that show theirs, `has_anchor` answering whether a knot is a selected
/// anchor and `several` whether more than one point is selected ([`Anchors::several`]). A selected segment has two
/// handles, the out handle of its first anchor and the in handle of its second, which show whatever `shown` is;
/// `HandlesShown::OneAnchor` leaves out the anchors' handles while `several`. A retracted handle and the handles of a
/// subpath the selection does not show are left out.
fn handles_of(
    paths: &[EditPath],
    sel: &PathSelection,
    segments: Option<&SelectedSegments>,
    has_anchor: impl Fn(u64, KnotRef) -> bool,
    several: bool,
    shown: HandlesShown,
    view: &CanvasView,
) -> Vec<(usize, KnotRef, egui::Pos2)> {
    let mut out = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        // The first and the second anchors of the path's selected segments.
        let (starts, ends): (HashSet<KnotRef>, HashSet<KnotRef>) = picked_segments(segments, path.key)
            .iter()
            .filter_map(|s| {
                let (a, b) = path.subpaths.get(s.subpath)?.segment_ends(s.knot)?;
                Some((KnotRef::new(s.subpath, a), KnotRef::new(s.subpath, b)))
            })
            .unzip();
        for knot_ref in path.knot_refs().filter(|k| sel.shows(path.key, k.subpath)) {
            let Some(knot) = path.knot(knot_ref) else { continue };
            for side in [HandleSide::In, HandleSide::Out] {
                let of_anchor = || has_anchor(path.key, knot_ref) || next_to_selected(path, &has_anchor, knot_ref, side);
                let of_segment = if side == HandleSide::Out { starts.contains(&knot_ref) } else { ends.contains(&knot_ref) };
                let wanted = match shown {
                    HandlesShown::All => true,
                    HandlesShown::OneAnchor => of_segment || (!several && of_anchor()),
                    _ => of_segment || of_anchor(),
                };
                if wanted && !knot.retracted(side) {
                    out.push((index, knot_ref, view.to_screen(knot.handle(side))));
                }
            }
        }
    }
    out
}

/// Whether `side` of `knot` is the handle of a segment that a selected anchor ends: the previous anchor's out handle
/// or the next anchor's in handle, across a closed subpath's seam too.
fn next_to_selected(path: &EditPath, has_anchor: &impl Fn(u64, KnotRef) -> bool, knot: KnotRef, side: HandleSide) -> bool {
    let Some(sub) = path.subpaths.get(knot.subpath) else { return false };
    let count = sub.knots.len();
    if side == HandleSide::Out {
        return sub.segment_ends(knot.knot).is_some_and(|(_, next)| has_anchor(path.key, KnotRef::new(knot.subpath, next)));
    }
    let previous = (knot.knot + count.saturating_sub(1)) % count.max(1);
    sub.segment_ends(previous).is_some_and(|(previous, _)| has_anchor(path.key, KnotRef::new(knot.subpath, previous)))
}

/// Whether the active tool draws its own points over the paths: the Curvature tool while it has a draft.
fn tool_draws_points(app: &mut VectorcraftApp) -> bool {
    if app.session.tool_id() != "curvature" {
        return false;
    }
    let view = app.view_info();
    app.session.overlays(view).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::CurvePoint { .. }))
}

/// The end of an open path that the active tool is drawing on from, while the first anchors of paths are marked and the
/// canvas shows the `current` document.
fn continued_end(app: &mut VectorcraftApp, current: bool) -> Option<ContinuedEnd> {
    if !current || !app.session.prefs.mark_path_start {
        return None;
    }
    let view = app.view_info();
    app.session.tool_continued_end(view)
}

/// Whether document `st` has nothing to mark: nothing selected, and no path that a tool draws on from its end.
fn nothing_to_mark(st: &DocState, continued: Option<ContinuedEnd>) -> bool {
    st.selection.is_empty() && st.selection.key.is_none() && st.selection.key_anchor.is_none() && continued.is_none()
}

/// Shows the marks of the selection in window `win`'s document in the canvas body, in the order the old canvas drew
/// them: the hover outline, the outlines, the anchors, then the dots. They show only with the edges on, and not on the
/// document of a Revolve edit. A `Pane` body is display-only, so it shows no hover.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, win: Win, kind: BodyKind) {
    let current = super::shows_current(app, win);
    if !app.ui.view.edges || (current && super::revolve_editing(app)) {
        return;
    }
    let rect = space.view.rect;
    // Measured once per revision and kept; `outlines` reads it.
    app.selection_bounds_of(win.0);
    let tool_points = current && tool_draws_points(app);
    let continued = continued_end(app, current);
    // While Cmd is held, the marks of the selection tool a press borrows.
    let tool = super::shown_tool(app, ui.ctx());
    let hovered = if kind == BodyKind::Live {
        // The pointer hovers in the live view alone, so only that view's moves hold the hover back.
        let wait = super::cursor::hover_wait(&mut app.canvas.view_moved, ViewKey::of(&space.view), craft::ui::runtime::frame::clock(ui.ctx()));
        if let Some(secs) = wait {
            ui.ctx().request_repaint_after_secs(secs as f32);
        }
        app.hover_doc.and_then(|at| hover_target(app, tool, at, super::held_mods_for(app, ui.ctx()), space.view.zoom, wait.is_none()))
    } else {
        None
    };
    let Some(st) = app.session.documents().get(win.0) else { return };
    if let Some((h, arrow)) = hovered {
        HoverOutline::new(tl!("Object highlight"), Some(HoverShape::Path(h.path))).color(DataColor::new(h.color)).show_at(ui, rect);
        if let Some(arrow) = arrow {
            HoverOutline::new(tl!("Type side"), Some(HoverShape::Path(arrow))).color(DataColor::new(h.color)).show_at(ui, rect);
        }
    } else if kind != BodyKind::Pane && app.hover_doc.is_none() {
        app.canvas.hover_outline.clear();
    }
    if kind == BodyKind::Live
        && current
        && app.ui.search_replace_panel.highlight_active
        && app.ui.search_replace_panel.highlighted_doc == Some(st.uid)
        && app.ui.search_replace_panel.highlighted_revision == st.revision
        && !app.ui.search_replace_panel.highlighted_ids.is_empty()
    {
        let hides = view_hides(app);
        let boxes = st.doc.node_boxes();
        let resolved: Vec<_> = app
            .ui
            .search_replace_panel
            .highlighted_ids
            .iter()
            .take(crate::panels::search_replace::HIGHLIGHT_LIMIT)
            .filter_map(|&raw| drawn_object(&st.doc, NodeId(raw)))
            .collect();
        let mut combined = craft_geom::BezPath::new();
        if too_many_anchors(resolved.iter().map(|n| &**n), hides) {
            for node in &resolved {
                if let Some(b) = node.geometric_bounds_with(boxes.of(node)) {
                    combined.extend(bounds_path(b));
                }
            }
        } else {
            for node in &resolved {
                combined.extend(node_outline(node, &boxes, hides));
            }
        }
        if !combined.elements().is_empty() {
            HoverOutline::new(tl!("Find match highlight"), Some(HoverShape::Path(combined)))
                .color(DataColor::new(Color32::from_rgb(255, 140, 0)))
                .show_at(ui, rect);
        }
    }
    let view = view_key(app, st, tool, tool_points, continued);
    if nothing_to_mark(st, continued) {
        // A temporary deselection paints no marks. Keep the last selection's marks only
        // while the same drawing and display settings still hold them.
        if app.canvas.selection_marks.as_ref().is_some_and(|kept| kept.view != view || kept.doc.as_ptr() != Arc::as_ptr(&st.doc)) {
            app.canvas.selection_marks = None;
        }
        return;
    }
    let key = marks_key(st, view);
    let kept = app.canvas.selection_marks.take();
    let build = || SelectionMarks::build(app, st, tool, tool_points, continued, (key, view));
    let marks = match kept {
        Some(kept) if kept.key == key => kept,
        Some(kept) if kept.view == view && kept.selection == st.selection => kept.follow(st, key).unwrap_or_else(build),
        _ => build(),
    };
    for o in &marks.outlines {
        let mut outline = SelectionOutline::solid("Selection", &o.paths).color(DataColor::new(o.color)).revision(o.revision);
        if let Some(key) = &o.key {
            outline = outline.key(key);
        }
        outline.show_at(ui, rect);
    }
    paint_anchor_marks(ui, rect, &marks);
    let dots = &marks.dots;
    let registrations_visible = app.ui.screen_mode != 3;
    if !dots.is_empty(registrations_visible) {
        SelectionDots { common: Common::new(), dots, registrations_visible }.label(tl!("Selection dots")).show_at(ui, rect);
    }
    app.canvas.selection_marks = Some(marks);
}

/// The outlines, anchors and dots `show` draws, kept between passes while their [`marks_key`] stays: a frame with
/// nothing changed walks no selected object. They are also kept while the document and the selection stay the same
/// under another revision, and moved with the selection when a move ([`vectorcraft_engine::Moved`]) took the document
/// they show to the one now.
pub(crate) struct SelectionMarks {
    key: u64,
    /// [`view_key`] of the state they were made for.
    view: u64,
    /// The selection they show.
    selection: vectorcraft_doc::Selection,
    /// The document they show.
    doc: Weak<Document>,
    /// A document they show moved by a distance: the one they were built for and no distance, or the document the
    /// last move they followed started from and its distance. Each step of a drag starts from the document the drag
    /// began with ([`SelectionMarks::follow`]).
    from: (Weak<Document>, Vec2),
    outlines: Vec<Outlined>,
    anchors: Anchors,
    dots: Dots,
    /// The anchor marks as one mesh, from the last paint ([`AnchorMarks`]).
    mesh: std::cell::RefCell<Option<KeptMesh>>,
}

impl SelectionMarks {
    fn build(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool, continued: Option<ContinuedEnd>, (key, view): (u64, u64)) -> Self {
        #[cfg(test)]
        tests::MARKS_BUILT.with(|built| built.set(built.get() + 1));
        let doc = Arc::downgrade(&st.doc);
        Self {
            key,
            view,
            selection: st.selection.clone(),
            from: (doc.clone(), Vec2::ZERO),
            doc,
            outlines: outlines(app, st),
            anchors: anchors(app, st, tool, tool_points),
            dots: Dots { starts: path_starts(app, st, continued), ..dots(app, st) },
            mesh: std::cell::RefCell::new(None),
        }
    }

    /// The marks of `st`, whose [`marks_key`] is `key`, from these marks of the same selection and view: these marks
    /// when `st` shows the same document, these marks moved by `st`'s move when it took the document they show, or the
    /// document of [`SelectionMarks::from`], to the one `st` shows, else `None`.
    fn follow(mut self, st: &DocState, key: u64) -> Option<Self> {
        let now = Arc::as_ptr(&st.doc);
        if self.doc.as_ptr() != now {
            let moved = st.moved.as_ref().filter(|m| m.to.as_ptr() == now && m.selection == st.selection)?;
            let by = if moved.from.ptr_eq(&self.doc) {
                moved.by
            } else if moved.from.ptr_eq(&self.from.0) {
                moved.by - self.from.1
            } else {
                return None;
            };
            self.translate(by);
            self.from = (moved.from.clone(), moved.by);
            self.doc = moved.to.clone();
        }
        // The kept mesh shows these marks, so it stays theirs under the new key.
        let was = self.key;
        if let Some(kept) = self.mesh.get_mut().as_mut().filter(|kept| kept.key.marks == was) {
            kept.key.marks = key;
        }
        self.key = key;
        Some(self)
    }

    /// Moves every mark by `by`, and the kept mesh of the anchor marks with them when it can move as it is
    /// ([`KeptMesh::translate`]); otherwise the next paint tessellates the marks again.
    fn translate(&mut self, by: Vec2) {
        let mesh = self.mesh.get_mut();
        if mesh.as_mut().is_some_and(|kept| !kept.translate(by, knot_points(&self.anchors), &self.anchors.options)) {
            *mesh = None;
        }
        for (at, _) in &mut self.dots.registrations {
            *at += by;
        }
        let shift = craft_geom::Affine::translate(by);
        for o in &mut self.outlines {
            o.paths.iter_mut().chain(o.key.as_mut()).for_each(|path| path.apply_affine(shift));
            o.revision = outline_revision(&o.paths, o.key.as_ref(), o.color.to_array());
        }
        for knot in self.anchors.paths.iter_mut().chain(&mut self.anchors.plain).flat_map(|p| &mut p.subpaths).flat_map(|sp| &mut sp.knots) {
            knot.anchor += by;
            knot.in_ctrl += by;
            knot.out_ctrl += by;
        }
        let dots = &mut self.dots;
        for (at, _) in dots.origins.iter_mut().chain(&mut dots.centers).chain(&mut dots.key_anchor) {
            *at += by;
        }
        for at in &mut dots.starts {
            *at += by;
        }
    }
}

/// What the selection's marks are built from: the document and its selection (its uid and revision), and `view`, the
/// [`view_key`].
fn marks_key(st: &DocState, view: u64) -> u64 {
    let mut h = DefaultHasher::new();
    (st.revision, view).hash(&mut h);
    h.finish()
}

/// What the selection's marks are built from besides the document's content and the selection: the document (its
/// uid), the parts the view hides, Halftone Preview, the tool whose marks show, whether that tool draws its own points,
/// the path end the active tool draws on from, and the Selection & Anchor Display preferences.
fn view_key(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool, continued: Option<ContinuedEnd>) -> u64 {
    let mut h = DefaultHasher::new();
    let hides = view_hides(app);
    (st.uid, hides.templates, hides.guides, hidden(app, st), tool, tool_points).hash(&mut h);
    let prefs = &app.session.prefs;
    let continued = continued.map(|end| (end.path, end.subpath, end.other.x.to_bits(), end.other.y.to_bits()));
    (prefs.mark_path_start, continued).hash(&mut h);
    (prefs.anchor_size, prefs.show_handles_multiple_anchors, prefs.handle_style.as_str(), hides_whole_anchors(prefs, tool)).hash(&mut h);
    h.finish()
}

#[cfg(test)]
pub(super) mod tests;
