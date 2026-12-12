//! The selection's marks over the document: outlines, anchors and handles, the hover outline, and the dots (the
//! centre point, point type's origin, the key anchor). Each rule is a function of the app that returns what to draw;
//! `show` hands the results to the framework's controls, which keep what they stroke between passes.

use std::collections::HashMap;
use std::collections::hash_map::{DefaultHasher, Entry};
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
use craft::ui::style::{ComponentStyle, DataColor, StyleCx};
use craft_geom::{AnchorKind, BezPath, PathData, PathEl, Point, Vec2};
use egui::{Color32, Rect, Response, Shape, Stroke, StrokeKind, vec2};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::{DocState, Prefs, ViewInfo};
use vectorcraft_tools::Mods;

use super::cursor::ViewKey;
use super::outline::{
    ViewHides, c32, linked_crosses, node_outline, selection_hit_at, too_many_anchors, too_many_marks, too_many_to_mark_anchors, walk_drawn,
};
// PLAN: `BodyKind`, `Win` and `ViewKey::from(CanvasView)` are canvas-w10's (cv.S1, S2, S5); their paths here follow the contract.
use super::{BodyKind, VectorcraftApp, Win};
// PLAN: `anchors` takes `tool_points` because the Curvature tool's own points come from `session.overlays`, which only `show` may call (`&mut app`).

/// The anchor square's side at Selection & Anchor Display › Size 3, the default, in points, under a tool that edits
/// anchors ([`vectorcraft_tools::catalog::edits_anchors`]).
const ANCHOR_AT_DEFAULT_SIZE: f32 = 5.0;
/// How many points smaller the anchor squares are under a tool that does not edit anchors, such as the Selection tool.
const SELECTING_ANCHOR_SHRINK: f32 = 1.0;
/// The default of Selection & Anchor Display › Size.
const DEFAULT_SIZE: u32 = 3;
/// How many points bigger than the other selected anchors the key anchor's square is drawn.
const KEY_ANCHOR_GROW: f32 = 2.0;
/// The gap between the key anchor's square and the frame drawn around it.
const KEY_ANCHOR_GAP: f32 = 2.0;
/// The radius of point type's origin dot, in points.
const ORIGIN_RADIUS: f32 = 2.5;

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

/// What the anchors layer draws: the paths with their anchors, which are selected, and how they look.
pub(super) struct Anchors {
    /// The paths whose anchors show, keyed by node id.
    pub paths: Vec<EditPath>,
    /// The selected anchors and the selected segment.
    pub selection: PathSelection,
    /// The paths whose anchors show selected without direction handles: paths selected whole, or inside a container
    /// selected whole, under a tool that does not drag handles, and the paths inside a container selected whole under
    /// one that does ([`vectorcraft_tools::catalog::edits_anchors`]).
    pub plain: Vec<EditPath>,
    /// Every anchor of `plain`, selected.
    pub plain_selection: PathSelection,
    /// Anchors as squares, or as circles under the Curvature tool.
    pub shown: AnchorsShown,
    /// Whose direction handles show.
    pub handles: HandlesShown,
    /// How a selected segment shows.
    pub segment_mark: SegmentMark,
    /// The user's anchor size and handle style.
    pub options: PathOptionsSettings,
}

/// The outline of the object under the pointer and its layer colour.
pub(super) struct Hovered {
    /// The object's outline, in document units.
    pub path: BezPath,
    /// The object's layer colour.
    pub color: Color32,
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

/// The Path Options the anchors layer draws with under `tool`: Selection & Anchor Display › Size (1–7, one point per
/// step) and Handles. Anchors are [`SELECTING_ANCHOR_SHRINK`] smaller under a tool that does not edit anchors. One
/// builder, so every overlay reads the preference the same way.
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
/// Size, one point bigger or smaller per step of Selection & Anchor Display › Size, as the anchors grow. The tools take
/// a press on the handles at the same side ([`vectorcraft_tools::box_handle_side`]).
pub(super) fn box_handle_side(prefs: &Prefs, theme_side: f32) -> f32 {
    vectorcraft_tools::box_handle_side(f64::from(theme_side), prefs.anchor_size) as f32
}

/// Points bigger (or smaller) than the default size, per step of Size.
fn grow(prefs: &Prefs) -> f32 {
    prefs.anchor_size.clamp(1, 7) as f32 - DEFAULT_SIZE as f32
}

/// The mark rules do not apply: Halftone Preview selects its dots, whose marks would hide the art.
fn hidden(app: &VectorcraftApp) -> bool {
    crate::dialogs::halftone::previewing(app)
}

/// Whether the selection has too many points to outline and cross in `app`'s view: its bounds stand for it.
fn too_big(app: &VectorcraftApp, st: &DocState) -> bool {
    too_many_marks(st.selection.objects.iter().filter_map(|id| st.doc.node(*id)), ViewHides::of(app))
}

/// Whether the selection has too many points for its anchors and handles to be marked in `app`'s view: its outlines
/// still show.
fn too_many_to_mark(app: &VectorcraftApp, st: &DocState) -> bool {
    too_many_to_mark_anchors(st.selection.objects.iter().filter_map(|id| st.doc.node(*id)), ViewHides::of(app))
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
    if hidden(app) {
        return out;
    }
    let (sel, symbols, hides) = (&st.selection, st.doc.symbol_boxes(), ViewHides::of(app));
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
            let Some(node) = st.doc.node(*id) else { continue };
            // Linked images and placed documents are also crossed from corner to corner.
            for path in [node_outline(node, &symbols, hides), linked_crosses(node, hides)] {
                if !path.elements().is_empty() {
                    group(&mut out, color_of(*id)).paths.push(path);
                }
            }
        }
        for (blend, spine) in blend_spines(st) {
            group(&mut out, color_of(blend)).paths.push(spine.to_bezpath());
        }
    }
    if let Some((key, node)) = sel.key.and_then(|key| Some((key, st.doc.node(key)?))) {
        let path = if too_many_anchors([node], hides) {
            node.geometric_bounds_with(&symbols).map(bounds_path)
        } else {
            Some(node_outline(node, &symbols, hides))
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
    let mut seen: Vec<NodeId> = vec![];
    let mut spines = vec![];
    for id in &st.selection.objects {
        let Some(blend) = [Some(*id), st.doc.parent_of(*id)].into_iter().flatten().find(is_blend).filter(|b| !seen.contains(b)) else { continue };
        seen.push(blend);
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

/// The points of a gradient mesh or an envelope's mesh, each an open subpath of one corner anchor.
fn grid_path(key: u64, points: impl Iterator<Item = Point>, color: Color32) -> EditPath {
    let subpaths = points.map(|p| EditSubpath::new(vec![Knot::corner(p)], false)).collect();
    EditPath::new(key, subpaths).colored(Some(srgba(color)))
}

/// The anchors and handles of the selection. An object selected whole has every anchor selected, and so do the
/// paths inside a group, compound path or clip group selected whole; with Direct Selection's partial selection only
/// the chosen anchors are, and a selected segment hollows the others. Direction handles show for a partial selection's
/// anchors, for a selected segment, and for a path selected whole when `tool` drags handles
/// ([`vectorcraft_tools::catalog::edits_anchors`]); every other path goes to [`Anchors::plain`], whose anchors show
/// without handles. `tool_points` is whether the tool draws its own points (the Curvature tool while it draws), which
/// leaves nothing here. `tool` is the tool whose marks show ([`super::shown_tool`]). Nothing when the selection has
/// too many points to mark ([`too_many_to_mark`]), and nothing during Halftone Preview.
pub(super) fn anchors(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool) -> Anchors {
    let curvature = tool == "curvature";
    let drags_handles = vectorcraft_tools::catalog::edits_anchors(tool);
    let prefs = &app.session.prefs;
    let mut out = Anchors {
        paths: vec![],
        selection: PathSelection::default(),
        plain: vec![],
        plain_selection: PathSelection::default(),
        shown: if curvature { AnchorsShown::Curvature } else { AnchorsShown::All },
        handles: if prefs.show_handles_multiple_anchors { HandlesShown::Selected } else { HandlesShown::OneAnchor },
        segment_mark: SegmentMark::Line,
        options: path_options(prefs, tool),
    };
    // `outlines` strokes each selected path once; the anchors layer adds no line of its own over it, only the selected
    // segment's.
    out.options.thickness = Some(0.0);
    if hidden(app) || too_many_to_mark(app, st) || (curvature && tool_points) {
        return out;
    }
    let (sel, hides) = (&st.selection, ViewHides::of(app));
    // The selected anchors by path, and the selected segment with its path.
    let mut chosen: Vec<(u64, Vec<KnotRef>)> = vec![];
    let mut plain: Vec<(u64, Vec<KnotRef>)> = vec![];
    let mut segment: Option<(u64, KnotRef)> = None;
    for id in &sel.objects {
        let Some(node) = st.doc.node(*id) else { continue };
        let partial = sel.partial(*id);
        let color = c32(st.doc.layer_color(*id));
        walk_drawn(node, hides, &mut |c| {
            let envelope = vectorcraft_doc::live::envelope_overlay(c).and_then(|(_, grid)| grid);
            let grid = match &c.kind {
                NodeKind::Mesh(m) => Some(m),
                _ => envelope.as_ref(),
            };
            if let Some(grid) = grid {
                out.paths.push(grid_path(c.id.0, grid.points.iter().map(|q| q.p), color));
                return;
            }
            let NodeKind::Path { path, .. } = &c.kind else { return };
            let segments = sel.segments.get(&c.id);
            // The handles the tools drag ([`vectorcraft_tools::direct`]'s `handle_anchors`): a partial selection's, a
            // selected segment's, and those of a path selected itself under a tool that edits anchors.
            if partial.is_none() && segments.is_none() && !(drags_handles && c.id == *id) {
                out.plain.push(edit_path(c.id.0, path, color));
                plain.push((c.id.0, path.anchors().map(|(si, ai, _)| KnotRef::new(si, ai)).collect()));
                return;
            }
            let edit = edit_path(c.id.0, path, color);
            if let Some(&(si, seg)) = segments.and_then(|s| s.iter().next()) {
                segment.get_or_insert((c.id.0, KnotRef::new(si, seg)));
                let mut endpoints = Vec::new();
                let mut endpoint_refs = Vec::new();
                for &(si, seg) in segments.into_iter().flatten() {
                    if let Some(subpath) = edit.subpaths.get(si)
                        && let Some((from, to)) = subpath.segment_ends(seg)
                        && let (Some(from), Some(to)) = (subpath.knots.get(from), subpath.knots.get(to))
                    {
                        for point in [from.anchor, to.anchor] {
                            endpoints.push(EditSubpath::new(vec![Knot::corner(point)], false));
                            endpoint_refs.push(KnotRef::new(endpoint_refs.len(), 0));
                        }
                    }
                }
                if !endpoints.is_empty() {
                    out.plain.push(EditPath::new(c.id.0, endpoints).colored(Some(Srgba::from(color))));
                    plain.push((c.id.0, endpoint_refs));
                }
            }
            out.paths.push(edit);
            // A selected segment shows the others' anchors hollow.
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
    for (key, spine) in blend_spines(st) {
        out.paths.push(edit_path(key.0, &spine, c32(st.doc.layer_color(key))));
    }
    // The path the overlay edits is the segment's, else the first with selected anchors; the rest draw selected.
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

/// The outline of the object under the pointer at document point `at`, at view `zoom`, for Smart Guides › Object
/// Highlighting: the object a click of the selection tools would pick, unless the click keeps the selection (the
/// object, or with the Selection tool selected art inside it, is selected) or the object has too many points.
/// None while the view moves (`still` false), under Snap to Grid or Pixel Preview, with a tool that is busy or is not
/// a selection tool, and with the preference off. `tool` is the tool whose marks show ([`super::shown_tool`]): while
/// Cmd is held, the selection tool a press borrows.
pub(super) fn hover(app: &VectorcraftApp, st: &DocState, tool: &str, at: Point, zoom: f64, still: bool) -> Option<Hovered> {
    let (view, prefs) = (&app.ui.view, &app.session.prefs);
    if !still || !view.smart_guides || !prefs.object_highlighting || view.snap_to_grid || view.pixel_preview {
        return None;
    }
    if app.session.tool_busy() || !matches!(tool, "selection" | "directSelection" | "groupSelection") {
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
    outline_of(st, id, ViewHides::of(app))
}

/// The hover outline of `id` in its layer colour, without the members `hides` leaves out, unless it has too many
/// points.
fn outline_of(st: &DocState, id: NodeId, hides: ViewHides) -> Option<Hovered> {
    let node = st.doc.node(id).filter(|n| !too_many_anchors([*n], hides))?;
    Some(Hovered { path: node_outline(node, &st.doc.symbol_boxes(), hides), color: c32(st.doc.layer_color(id)) })
}

/// The hover outline the canvas shows at document point `at` with the keys `held`: none while Space lends the view
/// tools, since a press then pans the view; with the Eyedropper, the object its click there acts on
/// ([`eyedropper_hover`]); else the selection tools' outline ([`hover`]). `tool`, `zoom` and `still` are as [`hover`]
/// takes them.
pub(super) fn hover_target(app: &mut VectorcraftApp, tool: &str, at: Point, held: Mods, zoom: f64, still: bool) -> Option<Hovered> {
    if held.space && (held.cmd || !app.session.tool_wants_text()) {
        return None;
    }
    if tool == "eyedropper" {
        return eyedropper_hover(app, at, held, still);
    }
    let st = app.session.active()?;
    hover(app, st, tool, at, zoom, still)
}

/// The outline of the object the Eyedropper's click at `at` with `mods` would act on
/// ([`vectorcraft_engine::Session::hover_object`]), for Smart Guides › Object Highlighting: the source of a plain
/// click (locked and template art included), the selected mesh it recolors, with Alt the object that gets the
/// selection's attributes, and with Shift the object the color comes from. A selected object is outlined too, since a
/// click on it still acts on it. None under the conditions [`hover`] names.
pub(super) fn eyedropper_hover(app: &mut VectorcraftApp, at: Point, mods: Mods, still: bool) -> Option<Hovered> {
    let (view, prefs) = (&app.ui.view, &app.session.prefs);
    if !still || !view.smart_guides || !prefs.object_highlighting || view.snap_to_grid || view.pixel_preview || app.session.tool_busy() {
        return None;
    }
    let info = app.view_info();
    let id = eyedropper_hover_object(app, at, mods, info)?;
    outline_of(app.session.active()?, id, ViewHides::of(app))
}

/// What the Eyedropper's hover object depends on: the point, the keys held, the document as it is, the selection and
/// isolation, the tool's options (an armed pick), the paint defaults and the selected gradient stop, the selection
/// tolerance, Eyedropper Options (the raster sample size), whether guides show and are locked, and the view's zoom and
/// Outline mode: everything the tool's context gives a click that can change what it acts on.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverObjectKey {
    at: Point,
    mods: Mods,
    doc: (u64, u64),
    selection: vectorcraft_doc::Selection,
    isolation: Option<NodeId>,
    options: serde_json::Value,
    paint: vectorcraft_tools::PaintDefaults,
    fill_active: bool,
    stop: Option<usize>,
    tolerance: f64,
    eyedropper: vectorcraft_engine::EyedropperOptions,
    guides: (bool, bool),
    zoom: f64,
    outline: bool,
}

/// [`vectorcraft_engine::Session::hover_object`] at `at`, found again only when its [`HoverObjectKey`] changes: over
/// an image, or with Shift held, finding it samples a color. The cached key is compared field by field, the cheap
/// fields first, and the key is copied only when it changed.
fn eyedropper_hover_object(app: &mut VectorcraftApp, at: Point, mods: Mods, view: ViewInfo) -> Option<NodeId> {
    let st = app.session.active()?;
    let s = &app.session;
    let cached = app.canvas.hover_object.as_ref().filter(|(k, _)| {
        let HoverObjectKey {
            at: k_at,
            mods: k_mods,
            doc,
            selection,
            isolation,
            options,
            paint,
            fill_active,
            stop,
            tolerance,
            eyedropper,
            guides,
            zoom,
            outline,
        } = k;
        *k_at == at
            && *k_mods == mods
            && *doc == (st.uid, st.revision)
            && *isolation == st.isolation
            && *fill_active == s.fill_active
            && *stop == s.shown_stop()
            && *tolerance == s.prefs.selection_tolerance
            && *eyedropper == s.prefs.eyedropper
            && *guides == (view.guides, s.guides_locked())
            && *zoom == view.zoom
            && *outline == view.outline
            && *selection == st.selection
            && *paint == s.paint
            && *options == s.tool_options()
    });
    if let Some((_, id)) = cached {
        return *id;
    }
    let key = HoverObjectKey {
        at,
        mods,
        doc: (st.uid, st.revision),
        selection: st.selection.clone(),
        isolation: st.isolation,
        options: app.session.tool_options(),
        paint: app.session.paint.clone(),
        fill_active: app.session.fill_active,
        stop: app.session.shown_stop(),
        tolerance: app.session.prefs.selection_tolerance,
        eyedropper: app.session.prefs.eyedropper,
        guides: (view.guides, app.session.guides_locked()),
        zoom: view.zoom,
        outline: view.outline,
    };
    let id = app.session.hover_object(at, mods, view);
    app.canvas.hover_object = Some((key, id));
    id
}

/// The dots of the selection: point type's origin, the centre of each object that shows it, and the key anchor.
pub(super) fn dots(app: &VectorcraftApp, st: &DocState) -> Dots {
    let mut out = Dots { grow: grow(&app.session.prefs), ..Dots::default() };
    if hidden(app) || too_big(app, st) {
        return out;
    }
    let symbols = st.doc.symbol_boxes();
    for id in &st.selection.objects {
        let Some(node) = st.doc.node(*id) else { continue };
        let color = c32(st.doc.layer_color(*id));
        if node.shows_center()
            && let Some(c) = node.center_point_with(&symbols)
        {
            out.centers.push((c, color));
        }
        if let NodeKind::Text(tx) = &node.kind
            && matches!(tx.kind, vectorcraft_doc::TextKind::Point)
        {
            out.origins.push((tx.xf * Point::ZERO, color));
        }
    }
    if let Some(((id, _), at)) = st.selection.key_anchor.zip(st.selection.key_anchor_point(&st.doc)) {
        out.key_anchor = Some((at, c32(st.doc.layer_color(id))));
    }
    out
}

/// The look of [`SelectionDots`]: the anchor square's side and the medium line.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
struct DotsStyle {
    #[style(metrics)]
    metrics: Metrics,
    /// The side of a selected anchor's square.
    side: f32,
    /// The width of the key anchor's frame.
    heavy: f32,
}

/// The dots of the selection, painted over the canvas: no pointer, key or accessibility node.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct SelectionDots<'a> {
    #[common]
    common: Common,
    dots: &'a Dots,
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
        let side = style.side + dots.grow;
        for &(at, color) in &dots.centers {
            painter.painter.add(Shape::rect_filled(square(at, side), 0.0, color));
        }
        for &(at, color) in &dots.origins {
            painter.painter.add(Shape::circle_filled(view.to_screen(at), ORIGIN_RADIUS, color));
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
        let sides = [anchor, handle, halo_side(anchor, &key.look), halo_side(handle, &key.look)];
        // Below this side the tessellator draws a filled square as a line, which it rounds other ways.
        let feathering = if key.options.feathering { key.options.feathering_size_in_pixels / ppp_f32 } else { 0.0 };
        if sides.iter().any(|side| *side <= 2.0 * feathering) {
            return false;
        }
        // At or below this width or height the tessellator draws a square's edge, `look.thin` wide and inside the
        // square, as a fill of the whole square.
        let covers = |r: &Rect| r.size().min_elem() <= 2.0 * key.look.thin + 0.5 * feathering;
        for p in points {
            let (from, to) = (screen(p), screen(p + by));
            if !(area.contains(from) && area.contains(to) && whole(from.x, to.x, pixels[0]) && whole(from.y, to.y, pixels[1])) {
                return false;
            }
            for side in sides {
                let (a, b) = (Rect::from_center_size(from, egui::Vec2::splat(side)), Rect::from_center_size(to, egui::Vec2::splat(side)));
                // The tessellator tests the built square's `f32` width and height, which can come out below `side` and
                // differ before and after the move by their rounding.
                if covers(&a) != covers(&b)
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
    handles: HandlesShown,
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
            handles: anchors.handles,
            shown: anchors.shown,
            segment_mark: anchors.segment_mark,
            options: &anchors.options,
        },
        MarkSet {
            paths: &anchors.plain,
            selection: &anchors.plain_selection,
            handles: HandlesShown::OneAnchor,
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
                let mesh = Arc::new(tessellate(shapes, &key));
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
fn tessellate(shapes: Vec<Shape>, key: &MeshKey) -> egui::Mesh {
    #[cfg(test)]
    tests::MESHES_BUILT.with(|built| built.set(built.get() + 1));
    let mut tessellator = egui::epaint::Tessellator::new(key.pixels_per_point, key.options, [1, 1], Vec::new());
    tessellator.set_clip_rect(key.clip);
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

/// The side of an anchor's mark, then of a direction handle's end, under `options`.
fn mark_sides(options: &PathOptionsSettings, look: &MarkLook) -> [f32; 2] {
    let anchor = options.anchor_size.unwrap_or(look.anchor);
    [anchor, handle_end_side(options.handles, anchor, look.anchor, look.large)]
}

/// The side of the halo ring under a mark `side` across: the mark, its edge and the ring on each side.
fn halo_side(side: f32, look: &MarkLook) -> f32 {
    side + look.thin + 2.0 * look.halo_width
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
/// ([`handle_end_fill`]): every outline, the selected segment, then of the anchors and handles near `rect` and the
/// handles of the other paths' selected anchors that reach near `rect`: every handle's line, then every handle's end,
/// then every anchor. Each anchor and handle end paints over a ring in the halo color just outside its edge, and its
/// fill and edge are one shape under `joins`.
fn mark_shapes(out: &mut Vec<Shape>, set: &MarkSet<'_>, view: &CanvasView, rect: Rect, look: &MarkLook, joins: Option<Joins>) {
    let options = set.options;
    let option_color = options.color.map(|[r, g, b]| Color32::from(Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)));
    let path_color = |path: &EditPath| path.color.map(Color32::from);
    let [anchor_side, handle_side] = mark_sides(options, look);
    let circles = set.shown == AnchorsShown::Curvature;
    let line = |out: &mut Vec<Shape>, points: Vec<egui::Pos2>, closed: bool, segment: bool, color: Option<Color32>| {
        let named = if segment { look.thick } else { look.medium };
        let ink = color.unwrap_or(look.line);
        match options.thickness {
            Some(thickness) => {
                if segment {
                    stroke_line(out, points.clone(), closed, Stroke::new(thickness, ink));
                    stroke_line(out, points, closed, Stroke::new(named, ink));
                } else {
                    stroke_line(out, points, closed, Stroke::new(thickness, ink));
                }
            }
            None => stroke_line(out, points, closed, Stroke::new(named, ink)),
        }
    };
    for path in set.paths {
        let color = path.color.map(Color32::from).or(option_color);
        for sub in &path.subpaths {
            for (points, closed) in path_runs(view, &sub.bez_path()) {
                line(out, points, closed, false, color);
            }
        }
        if set.segment_mark == SegmentMark::Line
            && let Some(s) = set.selection.segment.filter(|_| set.selection.path == Some(path.key))
            && let Some(curve) = path.subpaths.get(s.subpath).and_then(|sub| sub.segment(s.knot))
        {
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
        let edge = Stroke::new(look.thin, color.unwrap_or(look.edge));
        let shape = |side: f32, fill: Color32, stroke: Stroke| {
            if circle {
                Shape::Circle(egui::epaint::CircleShape { center: at, radius: side / 2.0, fill, stroke })
            } else {
                Shape::Rect(egui::epaint::RectShape::new(Rect::from_center_size(at, egui::Vec2::splat(side)), 0.0, fill, stroke, StrokeKind::Inside))
            }
        };
        // The halo ring under the mark, just outside its edge.
        out.push(shape(halo_side(side, look), look.halo, Stroke::NONE));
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
    let shown = if circles { Vec::new() } else { shown_handles(set.paths, set.selection, &selected, set.handles, view) };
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
                if ends_near.contains(end) {
                    handle(&mut lines, &mut ends, path, knot_ref, end);
                }
            }
        }
    }
    if circles || set.handles == HandlesShown::All {
        out.extend(lines.into_iter().chain(ends).chain(anchors));
        return;
    }
    // The handles of anchors selected in paths other than the edited one whose end is near `rect`, or whose line from
    // the anchor may cross it.
    let near = ends_near;
    let edited = set.selection.path.map_or(0, |_| set.selection.anchors.len());
    for path in set.paths {
        if set.selection.path == Some(path.key) || !selected.listed.contains(&path.key) {
            continue;
        }
        let own = PathSelection::new(Some(path.key), Vec::new(), None);
        let listed = |key: u64, knot: KnotRef| selected.others.contains(&(key, knot));
        for (_, knot, end) in handles_of(std::slice::from_ref(path), &own, listed, selected.others_len + edited, set.handles, view) {
            let reaches = near.contains(end) || path.knot(knot).is_some_and(|k| Rect::from_two_pos(view.to_screen(k.anchor), end).intersects(near));
            if reaches {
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
    anchors: std::collections::HashSet<KnotRef>,
    others: std::collections::HashSet<(u64, KnotRef)>,
    listed: std::collections::HashSet<u64>,
    others_len: usize,
}

impl Selected {
    fn of(sel: &PathSelection) -> Self {
        Self {
            path: sel.path,
            anchors: sel.anchors.iter().copied().collect(),
            others: sel.others.iter().flat_map(|(key, knots)| knots.iter().map(|knot| (*key, *knot))).collect(),
            listed: sel.others.iter().map(|(key, _)| *key).collect(),
            others_len: sel.others.iter().map(|(_, knots)| knots.len()).sum(),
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

/// The handles that show for `sel`, in path order, in then out: each path's index, the knot and the end on screen.
fn shown_handles(
    paths: &[EditPath],
    sel: &PathSelection,
    selected: &Selected,
    shown: HandlesShown,
    view: &CanvasView,
) -> Vec<(usize, KnotRef, egui::Pos2)> {
    handles_of(paths, sel, |path, knot| selected.has_anchor(path, knot), sel.selected_len(), shown, view)
}

/// The handles that show, with `has_anchor` answering whether a knot is a selected anchor and `count` the number of
/// selected anchors `HandlesShown::OneAnchor` counts. A retracted handle and the handles of a subpath the selection
/// does not show are left out.
fn handles_of(
    paths: &[EditPath],
    sel: &PathSelection,
    has_anchor: impl Fn(u64, KnotRef) -> bool,
    count: usize,
    shown: HandlesShown,
    view: &CanvasView,
) -> Vec<(usize, KnotRef, egui::Pos2)> {
    let mut out = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let segment_ends = sel.segment.filter(|_| sel.path == Some(path.key)).and_then(|s| {
            let (a, b) = path.subpaths.get(s.subpath)?.segment_ends(s.knot)?;
            Some((KnotRef::new(s.subpath, a), KnotRef::new(s.subpath, b)))
        });
        for knot_ref in path.knot_refs().filter(|k| sel.shows(path.key, k.subpath)) {
            let Some(knot) = path.knot(knot_ref) else { continue };
            for side in [HandleSide::In, HandleSide::Out] {
                let of_selection = || {
                    has_anchor(path.key, knot_ref)
                        || next_to_selected(path, &has_anchor, knot_ref, side)
                        || segment_ends.is_some_and(|(a, b)| (side == HandleSide::Out && a == knot_ref) || (side == HandleSide::In && b == knot_ref))
                };
                let wanted = match shown {
                    HandlesShown::All => true,
                    HandlesShown::OneAnchor => count == 1 && of_selection(),
                    _ => of_selection(),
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

/// The colour a Shift-click would sample at one point, kept so a still pointer does not sample again each frame.
#[derive(Clone, Copy)]
pub(crate) struct SampledColor {
    doc: (u64, u64),
    isolation: Option<NodeId>,
    at: Point,
    zoom: f64,
    outline: bool,
    /// Guides are hittable: shown, and not locked. The sampler skips them otherwise.
    guides: bool,
    sample_size: u32,
    /// Selection Tolerance, in pixels. The hit test uses it, so a change with the pointer still must sample again.
    tolerance: f64,
    color: Option<vectorcraft_color::Color>,
}

/// Whether the sampling ring stays hidden. General › Show Sampling Ring turns it off. It shows for a Shift-click of
/// the Eyedropper, and for Alt+Shift on the Live Paint Bucket, which samples one colour into the bucket's paint.
/// It stays hidden when that click would not sample one colour: Shift+Alt on the Eyedropper appends an appearance,
/// Alt on the bucket copies a paint, Space pans or turns the view, Cmd lends a selection tool, Presentation Mode
/// and a busy tool take the press, an armed Image Trace or Brush Key Color pick uses the click itself, and an
/// armed stop or freeform-point pick whose target is no longer selected only switches back.
pub(super) fn sampling_ring_hidden(app: &VectorcraftApp, held: &Mods) -> bool {
    if !app.session.prefs.show_sampling_ring || app.ui.presenting() || app.session.tool_busy() {
        return true;
    }
    if live_paint_color_sample(app, held) {
        return held.space || held.cmd;
    }
    if app.session.tool_id() != "eyedropper" {
        return true;
    }
    if !held.shift
        || held.alt
        || held.space
        || held.cmd
        || eyedropper_pick_owns_the_click(app)
        || armed_stop_pick_only_switches_back(app)
        || armed_freeform_point_only_switches_back(app)
    {
        return true;
    }
    false
}

/// Alt+Shift with the Live Paint Bucket samples one colour under the pointer into the bucket's paint.
fn live_paint_color_sample(app: &VectorcraftApp, held: &Mods) -> bool {
    app.session.tool_id() == "livePaintBucket" && held.alt && held.shift
}

/// An Eyedropper pick armed for a freeform point whose point is no longer the selected one on this document: the
/// click switches back and does not sample ([`vectorcraft_tools::xform::EyedropperTool`]).
fn armed_freeform_point_only_switches_back(app: &VectorcraftApp) -> bool {
    app.session.tool_options().get("freeformPoint").and_then(|v| v.as_str()).is_some() && app.session.pick_freeform_point().is_none()
}

/// An Eyedropper pick armed for a stop of a tool's gradient (the Live Paint Bucket, the Shape Builder's fill) whose
/// stop is no longer selected: the click switches back and does not sample ([`vectorcraft_tools::xform::EyedropperTool`]).
fn armed_stop_pick_only_switches_back(app: &VectorcraftApp) -> bool {
    if app.session.tool_returns_to().is_none() || !app.session.tool_paints(!app.session.fill_active) {
        return false;
    }
    let vectorcraft_color::Paint::Gradient(g) = crate::panels::active_paint(app) else {
        return true;
    };
    app.session.selected_stop().is_none_or(|i| i >= g.gradient.stops.len())
}

/// Image Trace's Ignore Color pick and Brush Options' Key Color pick spend the next click on themselves.
fn eyedropper_pick_owns_the_click(app: &VectorcraftApp) -> bool {
    let options = app.session.tool_options();
    let trace = options.get("imageTraceIgnoreColor").is_some_and(|v| !v.is_null());
    let brush = options.get("brushKeyColor").and_then(|v| v.as_bool()).unwrap_or(false);
    trace || brush
}

/// The two colours of the Shift sampling ring at `at`. The top is the single colour a Shift-click would sample
/// there, a point on a gradient included. The bottom is the solid that click replaces: an armed freeform point,
/// the selected gradient stop while a stop pick is armed, or the fill of picked mesh points on other art. `mods`
/// is the keys held this frame, so the mesh lookup stores the hover the outline then reuses. A gradient, a
/// pattern or None behind the active proxy, with nothing armed, leaves the bottom empty.
pub(super) fn sampling_colors(
    app: &mut VectorcraftApp,
    at: Point,
    mods: Mods,
) -> (Option<vectorcraft_color::Color>, Option<vectorcraft_color::Color>) {
    (sampled_color(app, at), sampling_bottom(app, at, mods))
}

/// [`Session::eyedropper_sample_color`] at `at`, again only when the document, the point or the view that a sample
/// depends on has changed.
fn sampled_color(app: &mut VectorcraftApp, at: Point) -> Option<vectorcraft_color::Color> {
    let st = app.session.active()?;
    let doc = (st.uid, st.revision);
    let isolation = st.isolation;
    let view = app.view_info();
    let guides = view.guides && !app.session.guides_locked();
    let sample_size = app.session.prefs.eyedropper.sample_size;
    let tolerance = app.session.prefs.selection_tolerance;
    if let Some(kept) = app.canvas.sample_color
        && kept.doc == doc
        && kept.isolation == isolation
        && kept.at == at
        && kept.zoom == view.zoom
        && kept.outline == view.outline
        && kept.guides == guides
        && kept.sample_size == sample_size
        && kept.tolerance == tolerance
    {
        return kept.color;
    }
    let (zoom, outline) = (view.zoom, view.outline);
    let color = app.session.eyedropper_sample_color(at, view);
    app.canvas.sample_color = Some(SampledColor { doc, isolation, at, zoom, outline, guides, sample_size, tolerance, color });
    color
}

/// The colour a Shift-click replaces. An armed freeform point wins, as the click handles it first, then the
/// selected gradient stop while the stop eyedropper is out, then the fill of picked mesh points when the click
/// writes those points, otherwise the solid behind the active proxy.
fn sampling_bottom(app: &mut VectorcraftApp, at: Point, mods: Mods) -> Option<vectorcraft_color::Color> {
    if let Some(color) = armed_freeform_point_color(app) {
        return Some(color);
    }
    let paint = crate::panels::active_paint(app);
    if stop_sampling(app)
        && let vectorcraft_color::Paint::Gradient(g) = &paint
        && let Some(i) = app.session.selected_stop()
        && let Some(stop) = g.gradient.stops.get(i)
    {
        return Some(stop.color);
    }
    if let Some(color) = mesh_point_fill_written_at(app, at, mods) {
        return Some(color);
    }
    paint.color()
}

/// The colour of the freeform point an armed pick writes (`paint.freeform.setPoint` on the proxy in front).
fn armed_freeform_point_color(app: &VectorcraftApp) -> Option<vectorcraft_color::Color> {
    let index = app.session.pick_freeform_point()?;
    let (freeform, _) = app.session.proxy_freeform(!app.session.fill_active)?;
    Some(freeform.points.get(index)?.color)
}

/// The fill of the first picked mesh point when a Shift-click at `at` writes those points. None when the pointer is
/// on one of those meshes: that click samples into the well in front instead. The source is the cached hover the
/// outline draws next, looked up with the same `mods`.
fn mesh_point_fill_written_at(app: &mut VectorcraftApp, at: Point, mods: Mods) -> Option<vectorcraft_color::Color> {
    if app.session.tool_id() != "eyedropper" || app.session.tool_options().get("stop").and_then(|v| v.as_str()).is_some() {
        return None;
    }
    let points = app.session.fill_mesh_points();
    if points.is_empty() {
        return None;
    }
    let view = app.view_info();
    let source = eyedropper_hover_object(app, at, mods, view);
    if source.is_some_and(|id| points.iter().any(|(mesh, _)| *mesh == id)) {
        return None;
    }
    app.session.proxy_paints().0.color()
}

/// Shift with the Eyedropper is sampling into a gradient stop (the panel's stop eyedropper).
fn stop_sampling(app: &VectorcraftApp) -> bool {
    app.session.tool_options().get("stop").and_then(|v| v.as_str()).is_some() && app.session.selected_stop().is_some()
}

/// Shift held with the Eyedropper: a ring whose top half is the colour a click would sample and whose bottom half
/// is the colour that click replaces. The centre is the pointer on the screen. The sample is `hover_doc`, which the
/// tool pass stored from that pointer through the view after this frame's scroll, so a zoom that does not move the
/// pointer does not leave the ring showing another point's colour.
fn sampling_ring(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, still: bool, held: Mods) {
    if !still {
        return;
    }
    if sampling_ring_hidden(app, &held) {
        return;
    }
    let Some(at) = app.hover_doc else { return };
    let center = ui.input(|i| i.pointer.hover_pos()).filter(|p| space.view.rect.contains(*p)).unwrap_or_else(|| space.view.to_screen(at));
    let (top, bottom) = sampling_colors(app, at, held);
    let shown = |c: vectorcraft_color::Color| {
        let [r, g, b, a] = c.to_rgba8(1.0);
        Color32::from_rgba_unmultiplied(r, g, b, a)
    };
    // The colour band is 14 px thick, starting at a 45 px hole. A second band of the same
    // thickness, opaque mid-gray, sits outside it as the border.
    const INNER: f32 = 45.0;
    const BAND: f32 = 14.0;
    const MID: f32 = INNER + BAND;
    const OUTER: f32 = MID + BAND;
    let border = Color32::from_rgb(128, 128, 128);
    let painter = ui.painter();
    // Where a colour half is missing, the gray band's inner edge is the one against the art.
    let add = |mesh| painter.add(Shape::Mesh(std::sync::Arc::new(mesh)));
    add(ring_half(center, MID, OUTER, true, border, top.is_none(), true));
    add(ring_half(center, MID, OUTER, false, border, bottom.is_none(), true));
    if let Some(c) = top {
        add(ring_half(center, INNER, MID, true, shown(c), true, false));
    }
    if let Some(c) = bottom {
        add(ring_half(center, INNER, MID, false, shown(c), true, false));
    }
}

/// One half of a sampling ring, screen pixels, y down. `top` is the upper semicircle.
/// `fade_inner` and `fade_outer` put a short transparent ramp on that edge so the curve is not a
/// hard pixel step. The arc is split finely enough that the outline reads as a circle.
fn ring_half(center: egui::Pos2, inner: f32, outer: f32, top: bool, color: Color32, fade_inner: bool, fade_outer: bool) -> egui::Mesh {
    const FEATHER: f32 = 1.5;
    const N: u32 = 64;
    let clear = color.gamma_multiply(0.0);
    let mut stops: Vec<(f32, Color32)> = Vec::with_capacity(4);
    if fade_inner {
        stops.push((inner, clear));
        stops.push(((inner + FEATHER).min(outer), color));
    } else {
        stops.push((inner, color));
    }
    if fade_outer {
        stops.push(((outer - FEATHER).max(inner), color));
        stops.push((outer, clear));
    } else {
        stops.push((outer, color));
    }
    let mut mesh = egui::Mesh::default();
    let nstops = stops.len() as u32;
    let (start, sweep) = if top { (-std::f32::consts::PI, std::f32::consts::PI) } else { (0.0, std::f32::consts::PI) };
    for i in 0..=N {
        let t = start + sweep * (i as f32) / (N as f32);
        let (s, c) = t.sin_cos();
        let d = vec2(c, s);
        for (r, col) in &stops {
            mesh.colored_vertex(center + d * *r, *col);
        }
        if i == 0 {
            continue;
        }
        for s in 0..nstops - 1 {
            let a = (i - 1) * nstops + s;
            let b = a + 1;
            let c = i * nstops + s;
            let d = c + 1;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    mesh
}

/// True once the view has rested, so a moving view is not hit-tested again (#2452).
fn view_resting(app: &mut VectorcraftApp, ui: &egui::Ui, space: &CanvasSpace) -> bool {
    let wait = super::cursor::hover_wait(&mut app.canvas.view_moved, ViewKey::of(&space.view), craft::ui::runtime::frame::clock(ui.ctx()));
    if let Some(secs) = wait {
        ui.ctx().request_repaint_after_secs(secs as f32);
    }
    wait.is_none()
}

/// Shows the selection's marks in the canvas body, in the order the old canvas drew them: the hover outline, the
/// outlines, the anchors, then the dots. They show only with the edges on and outside a Revolve edit. A `Pane` body is
/// display-only, so it shows no hover. The Shift sampling ring is not one of those marks: it also shows with the
/// edges off, and it leaves the hover outline up.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, _win: Win, kind: BodyKind) {
    if super::revolve_editing(app) {
        return;
    }
    let held = super::held_mods(ui.ctx());
    // A drag in progress, including a pan that continues after Space is released, is not a sample.
    let show_ring = kind == BodyKind::Live && !sampling_ring_hidden(app, &held) && !super::in_gesture(app, ui.ctx());
    if !app.ui.view.edges && !show_ring {
        return;
    }
    let still = view_resting(app, ui, space);
    if show_ring {
        sampling_ring(app, ui, space, still, held);
    }
    if !app.ui.view.edges {
        return;
    }
    let rect = space.view.rect;
    // Measured once per revision and kept; `outlines` reads it.
    app.selection_bounds();
    let tool_points = tool_draws_points(app);
    // While Cmd is held, the marks of the selection tool a press borrows.
    let tool = super::shown_tool(app, ui.ctx());
    let hovered = match (kind, app.hover_doc) {
        (BodyKind::Pane, _) | (_, None) => None,
        (_, Some(at)) => hover_target(app, tool, at, held, space.view.zoom, still),
    };
    let Some(st) = app.session.active() else { return };
    if let Some(h) = hovered {
        HoverOutline::new("Object highlight", Some(HoverShape::Path(h.path))).color(DataColor::new(h.color)).show_at(ui, rect);
    }
    let key = marks_key(app, st, tool, tool_points);
    let view = view_key(app, st, tool, tool_points);
    let marks = match app.canvas.selection_marks.take() {
        Some(kept) if kept.key == key => kept,
        Some(kept) if kept.view == view && kept.selection == st.selection => {
            kept.follow(st, key).unwrap_or_else(|| SelectionMarks::build(app, st, tool, tool_points, (key, view)))
        }
        _ => SelectionMarks::build(app, st, tool, tool_points, (key, view)),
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
    if !(dots.centers.is_empty() && dots.origins.is_empty() && dots.key_anchor.is_none()) {
        SelectionDots { common: Common::new(), dots }.label("Selection dots").show_at(ui, rect);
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
    fn build(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool, (key, view): (u64, u64)) -> Self {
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
            dots: dots(app, st),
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
    }
}

/// What the selection's marks are built from: the document and its selection (its uid and revision), and what
/// [`view_key`] hashes.
fn marks_key(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool) -> u64 {
    let mut h = DefaultHasher::new();
    (st.revision, view_key(app, st, tool, tool_points)).hash(&mut h);
    h.finish()
}

/// What the selection's marks are built from besides the document's content and the selection: the document (its
/// uid), the parts the view hides, Halftone Preview, the tool whose marks show, whether that tool draws its own points,
/// and the Selection & Anchor Display preferences.
fn view_key(app: &VectorcraftApp, st: &DocState, tool: &str, tool_points: bool) -> u64 {
    let mut h = DefaultHasher::new();
    let hides = ViewHides::of(app);
    (st.uid, hides.templates, hides.guides, hidden(app), tool, tool_points).hash(&mut h);
    let prefs = &app.session.prefs;
    (prefs.anchor_size, prefs.show_handles_multiple_anchors, prefs.handle_style.as_str()).hash(&mut h);
    h.finish()
}

#[cfg(test)]
pub(super) mod tests;
