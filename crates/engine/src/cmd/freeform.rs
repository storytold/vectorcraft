//! Freeform gradients: the points and lines of the freeform gradient behind the active proxy (the
//! Gradient panel's freeform section, the Color panel and the Gradient tool edit them through
//! these). Points are given in document coordinates; type runs keep them in text space.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::{Color, Freeform, FreeformMode, FreeformPoint, GradientKind, Paint};
use vectorcraft_doc::appearance::stroke_paint_bounds;
use vectorcraft_doc::{CharStyle, Document, Node, NodeId, NodeKind, TextObject};

use super::appearance::{edit_items, index_param};
use super::gradient::{StopOwner, item_paint_bounds, run_paint_mut};
use super::{
    CommandSpec, Result, Session, bad, cmd, color_value, has_doc, index, index_opt, is_reading_saved_step, number_or, point_indices, point_param,
    switch_or,
};
use crate::interaction::PreviewPointSelection;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "paint.freeform.addPoint",
            "Add Freeform Point",
            [],
            None,
            "{at: [x,y] (document coordinates), color? (default: the gradient's colour there; #rrggbbaa and #rgba are refused), keepModel?: bool (as paint.setFill), opacity?: 0..1 (or 0..100), spread?: 0..1 (or 0..100 %; the radius of pure colour around the point, a fraction of half the object's larger side; default 0), line?: true (join it to `from`, or the selected point: extends the line ending there, else starts one; without `from`, `fromAt` or a selected point this is an error), from?: point index to start the joined line from when `line` is true (default: the selected point), fromAt?: [x, y] (with `line: true`: the start point in document coordinates; each gradient finds its own point there, and a gradient without it gets the new point unjoined), prevAt?: [x, y] (with `line: true`: document coordinates of the neighbor of `from` on the active line so each gradient continues that line), lineIndex?: line index to extend when `line` is true (starts a new line when the start point is not an end of it; default: the line ending or starting at the start point), newLine?: true (with `line: true`: start a new line from the start point instead of extending a line there; cannot be used with `lineIndex` or `prevAt`), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} add a point to the freeform gradient (an unplaced one keeps its automatic points first) and select it. A saved step with `line: true`, no `lineIndex` and no selected point adds the point without joining a line. This and the other paint.freeform edits change only the characters selected by the Type tool when paint.editGradient does. On a path directly in a graph series, the graph also stores the edited gradient when it is on the topmost visible fill or stroke, as for the other paint.freeform edits (docs/mcp.md); on a graph label's row, or on a graph's axis line, tick mark or radar ring, the graph stores that object's topmost visible fill and stroke rows for every label or line of its kind (a line's gradient without its points); the points on a label's characters are not stored; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {index}",
            has_doc,
            add_point
        ),
        cmd!(
            "paint.freeform.setPoint",
            "Edit Freeform Point",
            [],
            None,
            "{index? (default: the selected point), at?: [x,y] (document coordinates), color? (#rrggbbaa and #rgba are refused), colorMode?: rgb|cmyk|grayscale|websafe (convert each targeted point's own color; cannot accompany color), keepModel?: bool (as paint.setFill), opacity?: 0..1 (or 0..100), spread?: 0..1 (or 0..100 %), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} move or recolour a point of the freeform gradient; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {index}",
            has_doc,
            set_point
        ),
        cmd!(
            "paint.freeform.deletePoint",
            "Delete Freeform Point",
            [],
            None,
            "{index? (default: the selected point), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} remove a point (never the last one); lines through it close up around it and lines left with one point go; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {index}",
            has_doc,
            delete_point
        ),
        cmd!(
            "paint.freeform.addLine",
            "Add Freeform Line",
            [],
            None,
            "{points: [index, …] (at least two), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} join points with a smooth line through them, in order; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {line}",
            has_doc,
            add_line
        ),
        cmd!(
            "paint.freeform.connectPoints",
            "Connect Freeform Points",
            [],
            None,
            "{from?: point index (default: the selected point), to: point index, fromAt?: [x, y] (the start point in document coordinates; must be given with `toAt`; each gradient finds its own point there, preferring the given `from` index when points share the place, and a gradient without one of the two points is left unchanged), toAt?: [x, y] (the end point in document coordinates; must be given with `fromAt`; prefers `to` when points share the place, and an error is returned when no edited gradient has both), prevAt?: [x, y] (document coordinates of the neighbor of `from` on the active line so each gradient continues that line), line?: line index to extend at `from` (starts a new line when `from` is not an end of it; an error when the gradient has no such line; default: the line ending or starting at `from`), newLine?: true (start a new line from `from` instead of extending a line there; cannot be used with `line` or `prevAt`), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} join point `to` to point `from` with a smooth line and select `to`: extend the line that ends or starts at `from`, else start a line from `from`; with `line`, extend that line at `from` (or start a new line when `from` is not an end of it) instead of another line there; lines are never merged, so a point on another line is shared and that line stays as it is; returns the index of a line a gradient actually changed, and changes nothing on an error; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {line}",
            has_doc,
            connect_points
        ),
        cmd!(
            "paint.freeform.splitLine",
            "Split Freeform Line",
            [],
            None,
            "{line: line index, segment: the segment from the line's point `segment` to the next, t?: 0..1 along it (default 0.5), ids?|id?, typePath?: selected type path id (only with type paths selected and no ids or id; edits that frame alone), stroke?: bool (default: the targeted item's kind, else the active proxy), item?: fill/stroke item index|null (omitted: the Appearance panel's active item when it is of the edited kind; without one, a Live Paint group's faces take a fill edit and its edges take a stroke edit), aligned?: bool (as paint.editGradient), target?: \"object\"|\"contents\"} add a point on a line there (colour, opacity and spread between the segment's ends) and select it; an error while the proxy shows the colors the active tool paints with (the Live Paint Bucket's, the Shape Builder's fill) and no ids, id or item are given → {index}",
            has_doc,
            split_line
        ),
        cmd!(
            "paint.freeform.selectPoint",
            "Select Freeform Point",
            [],
            None,
            "{index: point index | null to clear, typePath?: selected type path id, item?: frame paint row index|null (with typePath)} select a point of the freeform gradient behind the active proxy (the first selected object's; an index is an error while the proxy shows the colors the active tool paints with: the Live Paint Bucket's, the Shape Builder's fill): the point the Gradient tool, the Gradient and Color panels and Delete act on; Undo selects the point that was selected before the step it undoes, and Redo the point that was selected before that Undo → {index}",
            has_doc,
            select_point
        ),
        cmd!(
            query "paint.freeform.get",
            "Freeform Gradient",
            [],
            None,
            "{stroke?: bool (default: the active proxy)} the freeform gradient behind the proxy of the first selected object (an error while the proxy shows the colors the active tool paints with: the Live Paint Bucket's, the Shape Builder's fill) → {mode: points|lines, points: [{at: [x,y] (document coordinates), color, opacity, spread}], lines: [[index, …]], selected: index|null}",
            has_doc,
            get
        ),
    ]
}

const NOT_FREEFORM: &str = "the paint is not a freeform gradient (apply one with paint.editGradient {kind: \"freeform\"})";

/// "<the colors> have no freeform points" for the tool whose colors the fill (or stroke, `stroke`)
/// proxy shows ([`Session::painting_tool`]): the Live Paint Bucket's colors, the Shape Builder's
/// fill. None when the proxy shows the selection's paint.
fn tool_no_points(s: &Session, stroke: bool) -> Option<&'static str> {
    s.painting_tool(stroke).map(|id| match id {
        "shapeBuilder" => "the Shape Builder's fill has no freeform points",
        _ => "the Live Paint Bucket's colors have no freeform points",
    })
}

/// The error of `paint.freeform.get` and `paint.freeform.selectPoint` when the active proxy shows no freeform gradient:
/// while the active tool paints with the chosen colors of that kind, the proxy shows them, which have none.
fn no_proxy_freeform(s: &Session, stroke: bool) -> &'static str {
    tool_no_points(s, stroke).unwrap_or(NOT_FREEFORM)
}

fn frame_freeform_source(doc: &Document, stroke: bool, mut rows: impl Iterator<Item = (NodeId, Option<usize>)>) -> Option<(Node, Option<usize>)> {
    rows.find_map(|(id, item)| {
        let frame = super::typepath::shape_of(doc.node(id)?)?;
        matches!(frame.proxy_paint_only(stroke, item), Some(Paint::Gradient(g)) if g.gradient.kind == GradientKind::Freeform).then_some((frame, item))
    })
}

/// [`Node::proxy_freeform`] for the first of the characters `scope` ([`Session::proxy_text_selection`]) selects.
pub(super) fn characters_freeform(doc: &Document, scope: (NodeId, usize, usize, bool), stroke: bool) -> Option<(Freeform, f64)> {
    let (_, _, text, style) = super::paint::selected_character_styles(doc, scope).into_iter().next()?;
    character_freeform(text, style, stroke)
}

pub(super) fn character_freeform(text: &TextObject, style: &CharStyle, stroke: bool) -> Option<(Freeform, f64)> {
    let paint = if stroke { &style.stroke } else { &style.fill };
    let Paint::Gradient(g) = paint else { return None };
    if g.gradient.kind != GradientKind::Freeform {
        return None;
    }
    let b = text.local_bounds();
    let b = if stroke { stroke_paint_bounds(b, style.stroke_width) } else { b };
    let mut f = g.freeform_on(b).into_owned();
    f.transform(text.xf);
    Some((f, spread_scale(b) * text.xf.determinant().abs().sqrt()))
}

impl Session {
    /// Each selected run's freeform gradient in document coordinates, keyed by frame and start byte.
    pub fn proxy_character_freeforms(&self, stroke: bool) -> Vec<(NodeId, usize, Option<Freeform>)> {
        let Some((scope, st)) = self.proxy_text_selection().zip(self.active()) else { return vec![] };
        super::paint::selected_character_styles(&st.doc, scope)
            .into_iter()
            .map(|(id, byte, text, style)| (id, byte, character_freeform(text, style, stroke).map(|(f, _)| f)))
            .collect()
    }

    /// Each selected type path's freeform gradient in document coordinates.
    pub fn proxy_type_path_freeforms(&self, stroke: bool) -> Vec<(NodeId, Option<Freeform>)> {
        let Some(st) = self.active().filter(|st| st.selection.is_type_paths()) else { return vec![] };
        let row = if self.tool_id() == "gradient" {
            self.proxy_source(stroke).map(|(_, item)| item)
        } else {
            let params = json!({});
            super::typepath::gradient_targets(self, &params)
                .ok()
                .and_then(|ids| super::typepath::item(self, &params, &ids, !stroke, "paint.freeform.get").ok())
        };
        st.selection
            .objects
            .iter()
            .map(|&id| {
                let freeform = row.and_then(|item| st.doc.node(id).and_then(super::typepath::shape_of)?.proxy_freeform(stroke, item));
                (id, freeform.map(|(f, _)| f))
            })
            .collect()
    }

    fn frame_freeform_proxy(&self, stroke: bool) -> Option<(Node, Option<usize>)> {
        if self.tool_id() == "gradient" {
            let (frame, item) = self.proxy_source(stroke)?;
            return matches!(frame.proxy_paint_only(stroke, item), Some(Paint::Gradient(g)) if g.gradient.kind == GradientKind::Freeform)
                .then(|| (frame.into_owned(), item));
        }
        let st = self.active()?;
        let params = json!({});
        let ids = super::typepath::gradient_targets(self, &params).ok()?;
        let item = super::typepath::item(self, &params, &ids, !stroke, "paint.freeform.get").ok()?;
        frame_freeform_source(&st.doc, stroke, ids.into_iter().map(|id| (id, item)))
    }

    /// The selected freeform point (`paint.freeform.selectPoint`), while the gradient it was
    /// selected on is still the one behind the active proxy or the displayed frame annotator.
    /// Callers check it against the point count (an undo can remove points).
    pub fn selected_freeform_point(&self) -> Option<usize> {
        let (_, owner) = self.freeform_point?;
        let current = if self.active()?.selection.is_type_paths() && !self.tool_paints(!self.fill_active) {
            let (frame, item) = self.frame_freeform_proxy(!self.fill_active)?;
            StopOwner::type_path(self, frame.id, item, self.fill_active)
        } else {
            StopOwner::of(self)
        };
        let mark = mark_for_owner(self, current)?;
        if owner.freeform_mark().is_none() {
            return Some(mark.index);
        }
        let (freeform, _) = self.proxy_freeform(!self.fill_active)?;
        // The proxy can show a target the add command did not change.
        mark.in_paint(&freeform).ok()
    }

    /// Identity of a point added across several paints, while the displayed point is still selected.
    pub fn added_freeform_point_tag(&self, index: usize) -> Option<u64> {
        let (_, owner) = self.freeform_point?;
        let (tag, _) = owner.freeform_mark()?;
        (self.selected_freeform_point() == Some(index)).then_some(tag)
    }

    /// The freeform gradient behind the Fill (`stroke` false) or Stroke proxy, its points in
    /// document coordinates, and the length its spreads are fractions of there (see
    /// [`Node::proxy_freeform`]). `None` while an object of a symbol instance is selected
    /// ([`vectorcraft_doc::Selection::symbol_part`]): its points are in the symbol's coordinates.
    pub fn proxy_freeform(&self, stroke: bool) -> Option<(Freeform, f64)> {
        let sel = &self.active()?.selection;
        if sel.symbol_part.is_some() {
            return None;
        }
        if sel.is_type_paths() {
            if self.tool_paints(stroke) {
                return None;
            }
            let (frame, item) = self.frame_freeform_proxy(stroke)?;
            return frame.proxy_freeform(stroke, item);
        }
        if let Some(scope) = self.proxy_text_selection().filter(|_| !self.tool_paints(stroke)) {
            return characters_freeform(&self.active()?.doc, scope, stroke);
        }
        let (n, item) = self.proxy_source(stroke)?;
        n.proxy_freeform(stroke, item)
    }

    fn select_freeform_point(&mut self, i: Option<usize>, owner: StopOwner) {
        self.freeform_point = i.map(|i| (i, owner));
        // The point selected here stays when the preview on show is undone.
        if !self.previewing
            && let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut())
        {
            it.preview_removed_point = None;
        }
        if !self.previewing
            && let Some(removed) = self.held_removed_point()
        {
            *removed = None;
        }
        // Outside commands change the selection a dropped press restores, including an explicit
        // deselection. Tool actions and previews keep the press's selection for cancellation.
        if !self.in_tool_actions && !self.previewing && self.press_point.is_some() {
            self.press_point = Some(self.freeform_point);
        }
    }

    /// The point selection kept by the active document's interaction while a command from outside it runs.
    fn held_removed_point(&mut self) -> Option<&mut Option<PreviewPointSelection>> {
        let uid = self.active()?.uid;
        let held = self.held_interaction.as_mut().filter(|held| held.uid == uid)?;
        Some(&mut held.interaction.preview_removed_point)
    }
}

/// The owner of the requested paint kind and row, including the displayed or named frame.
fn point_owner(s: &Session, p: &Value, cmd: &str, fill: bool) -> Result<StopOwner> {
    let ids = match super::typepath::recorded_targets(s, p, cmd)? {
        Some(ids) => ids,
        None => super::typepath::gradient_targets(s, p)?,
    };
    if let Some(v) = p.get("typePath") {
        let id = v.as_u64().map(NodeId).filter(|id| ids.contains(id)).ok_or_else(|| bad(cmd, "`typePath` must name a selected type path"))?;
        let item = super::typepath::item(s, p, &[id], fill, cmd)?;
        return Ok(StopOwner::type_path(s, id, item, fill));
    }
    if !ids.is_empty() {
        let rows = super::typepath::row_items(s, p, &ids, fill, cmd)?;
        let found = if s.tool_id() == "gradient" && p.get("item").is_none() {
            s.frame_freeform_proxy(!fill)
        } else {
            frame_freeform_source(&s.doc()?.doc, !fill, ids.iter().filter_map(|id| rows.get(id).map(|item| (*id, *item))))
        };
        // A cleared paint still has an owner, so deselecting its point remains possible.
        let (id, item) = found
            .map(|(frame, item)| (frame.id, item))
            .or_else(|| ids.first().and_then(|id| rows.get(id).copied().map(|item| (*id, item))))
            .ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
        return Ok(StopOwner::type_path(s, id, item, fill));
    }
    let on_characters = super::gradient::characters_edit_stroke(s, p, cmd)?.is_some();
    Ok(StopOwner::for_paint(s, fill, p.get("item").map(|v| v.as_u64().map(index)), on_characters))
}

/// Where an edited paint lives: the map from the document to its space and the length its spreads
/// are fractions of.
#[derive(Clone, Copy)]
struct Space {
    to_paint: Affine,
    scale: f64,
}

/// The `opacity` / `spread` convention: 0..1, or a percentage above 1. A number below 0 or above 100
/// is an error. While a saved step plays, the nearest end is used, as when the step was recorded.
fn fraction(v: &Value, key: &str) -> std::result::Result<f32, String> {
    let x = v.as_f64().ok_or_else(|| format!("`{key}` must be a number"))?;
    if !(0.0..=100.0).contains(&x) && !is_reading_saved_step() {
        return Err(format!("`{key}` must be from 0 to 1, or a percentage up to 100, not {v}"));
    }
    Ok((if x > 1.0 { x / 100.0 } else { x }).clamp(0.0, 1.0) as f32)
}

/// The fields of a freeform point that a command was given.
struct PointFields {
    at: Option<Point>,
    color: Option<Color>,
    opacity: Option<f32>,
    spread: Option<f32>,
}

impl PointFields {
    /// The `at`, `color`, `opacity` and `spread` of `v`, each checked.
    fn read(v: &Value) -> std::result::Result<Self, String> {
        let at = v.get("at").map(|_| point_param(v, "at").ok_or("`at` must be [x, y]")).transpose()?;
        let color = v.get("color").map(|c| color_value(c).ok_or("`color` must be a colour")).transpose()?;
        let opacity = v.get("opacity").map(|o| fraction(o, "opacity")).transpose()?;
        let spread = v.get("spread").map(|s| fraction(s, "spread")).transpose()?;
        Ok(Self { at, color, opacity, spread })
    }

    /// Write the given fields to `pt`, with `at` mapped by `to_paint`.
    fn write(&self, pt: &mut FreeformPoint, to_paint: Affine) {
        pt.at = self.at.map_or(pt.at, |at| to_paint * at);
        pt.color = self.color.unwrap_or(pt.color);
        pt.opacity = self.opacity.unwrap_or(pt.opacity);
        pt.spread = self.spread.unwrap_or(pt.spread);
    }
}

/// The [`PointFields`] of a command, read before its edit. The color is as
/// the document stores it: an RGB color in a CMYK document becomes CMYK through the color settings
/// ([`super::paint::new_color`]).
fn point_fields(s: &Session, p: &Value, cmd: &str) -> Result<PointFields> {
    let fields = PointFields::read(p).map_err(|e| bad(cmd, e))?;
    Ok(PointFields { color: fields.color.map(|c| super::paint::new_color(s, p, c)), ..fields })
}

/// Parse the `freeform` param of a gradient paint (`{points: [{at, color, opacity?, spread?}],
/// lines?: [[index, …]], mode?}`; points in the paint's space). Lossless for
/// `vectorcraft_tools::params::freeform_json`.
pub(crate) fn parse_freeform(v: &Value) -> std::result::Result<Freeform, String> {
    let points = v.get("points").and_then(Value::as_array).ok_or("`freeform.points` must be an array")?;
    let mut f = Freeform::default();
    for (i, pv) in points.iter().enumerate() {
        let (Some(at), Some(color)) = (point_param(pv, "at"), pv.get("color").and_then(color_value)) else {
            return Err(format!("freeform point {i} needs `at` [x, y] and a valid `color`"));
        };
        let mut pt = FreeformPoint::new(at, color);
        PointFields::read(pv).map_err(|e| format!("freeform point {i}: {e}"))?.write(&mut pt, Affine::IDENTITY);
        f.points.push(pt);
    }
    if let Some(lines) = v.get("lines") {
        let lines = lines.as_array().ok_or("`freeform.lines` must be an array")?;
        for (i, l) in lines.iter().enumerate() {
            let ix = point_indices(l).ok_or_else(|| format!("freeform line {i} must be an array of point indices"))?;
            f.add_line(ix).map_err(|e| format!("freeform line {i}: {e}"))?;
        }
    }
    if let Some(m) = super::gradient::text(v, "mode").map_err(|e| format!("freeform: {e}"))? {
        f.mode = parse_mode(m)?;
    }
    Ok(f)
}

pub(crate) fn parse_mode(m: &str) -> std::result::Result<FreeformMode, String> {
    FreeformMode::parse(m).ok_or_else(|| format!("unknown freeform mode `{m}` (points, lines)"))
}

/// Edit the freeform points in paint space and store them when they change.
fn edit_paint<R>(
    paint: &mut Paint,
    bounds: Rect,
    to_doc: Affine,
    cmd: &str,
    f: impl FnOnce(&mut Freeform, Space) -> std::result::Result<R, String>,
) -> Result<R> {
    let Paint::Gradient(g) = paint else { return Err(bad(cmd, NOT_FREEFORM)) };
    if g.gradient.kind != GradientKind::Freeform {
        return Err(bad(cmd, NOT_FREEFORM));
    }
    let to_paint = if to_doc == Affine::IDENTITY { to_doc } else { to_doc.inverse() };
    let before = g.freeform_on(bounds);
    let mut ff = before.clone().into_owned();
    let result = f(&mut ff, Space { to_paint, scale: spread_scale(bounds) }).map_err(|e| bad(cmd, e))?;
    if ff != *before {
        g.set_freeform(ff);
        g.swatch = None;
    }
    Ok(result)
}

/// Run `f` on the freeform gradient behind the proxy of each target (the selection, or `ids`),
/// as one undo step; returns what it returned for the first. An unplaced gradient gets the
/// automatic points it shows first, and the stops follow the points' colours.
fn edit<R>(s: &mut Session, p: &Value, cmd: &str, mut f: impl FnMut(&mut Freeform, Space) -> std::result::Result<R, String>) -> Result<R> {
    edit_tracked(s, p, cmd, |ff, sp, _| f(ff, sp)).map(|(result, _)| result)
}

/// [`edit`], and whether it changes the paint the selection shows for its kind. `f`'s third
/// argument is true when the gradient it edits is the one the selection shows for that kind.
fn edit_tracked<R>(
    s: &mut Session,
    p: &Value,
    cmd: &str,
    mut f: impl FnMut(&mut Freeform, Space, bool) -> std::result::Result<R, String>,
) -> Result<(R, bool)> {
    // While the active tool paints with the chosen colors (the Live Paint Bucket's, the Shape
    // Builder's fill), the proxy shows them, and they have no freeform points (paint.freeform.get
    // finds none): an edit that names no target is refused. A bad `aligned`, `target` or `stroke`
    // is refused first, as it is otherwise.
    let recorded = super::typepath::recorded_targets(s, p, cmd)?;
    let kind = super::paint::tool_gradient_kind(s, p, cmd)?;
    if recorded.is_none() && p.get("typePath").is_none() && super::paint::for_tool(s, p, kind) {
        super::appearance::aligned(p, cmd)?;
        super::appearance::targets_contents(p)?;
        let none = tool_no_points(s, kind).unwrap_or(NOT_FREEFORM);
        return Err(bad(cmd, format!("{none} (give ids, id or item to edit an object's)")));
    }
    let mut type_paths = match &recorded {
        Some(ids) => ids.clone(),
        None => super::typepath::gradient_targets(s, p)?,
    };
    if let Some(v) = p.get("typePath") {
        let id = v.as_u64().map(NodeId).filter(|id| type_paths.contains(id)).ok_or_else(|| bad(cmd, "`typePath` must name a selected type path"))?;
        type_paths = vec![id];
    }
    let item = super::gradient::gradient_item_target(s, p, cmd)?;
    let stroke = super::gradient::gradient_edits_stroke_with_replay_targets(s, p, item, cmd, recorded.as_deref().unwrap_or_default())?;
    let item = item.of_kind(s, !stroke);
    let on_characters = super::gradient::characters_edit_stroke(s, p, cmd)?.is_some();
    // The art of a graph design in a series keeps the design's gradient; a Live Paint group's fill is on its faces and its
    // stroke on its edges.
    let ids = if on_characters {
        vec![]
    } else if type_paths.is_empty() {
        super::appearance::without_design_art(&s.doc()?.doc, item.targets_for(s, p, !stroke)?, cmd)?
    } else {
        type_paths.clone()
    };
    if ids.is_empty() && !on_characters {
        return Err(bad(cmd, "select an object with a freeform gradient"));
    }
    let shown_source = s.proxy_source_id(stroke);
    let shows_edited = on_characters || shown_source.is_some_and(|(id, _)| ids.contains(&id));
    let mut first = None;
    let mut apply = |paint: &mut Paint, b: Rect, to_doc: Affine, record: bool, shown: bool| -> Result<()> {
        let result = edit_paint(paint, b, to_doc, cmd, |ff, sp| f(ff, sp, shown))?;
        if record {
            first.get_or_insert(result);
        }
        Ok(())
    };
    if on_characters {
        let mut char_shown = false;
        super::gradient::edit_characters(s, stroke, false, |paint, b, xf, record| {
            if xf.determinant().abs() < 1e-12 {
                return Err(bad(cmd, "the type object is flattened to nothing"));
            }
            let shown = record && !char_shown;
            if record {
                char_shown = true;
            }
            apply(paint, b, xf, record, shown).map(|()| true)
        })?;
        let result = first.ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
        super::gradient::remember_character_paint(s, stroke);
        return Ok((result, shows_edited));
    }
    if !type_paths.is_empty() {
        let rows = super::typepath::row_items(s, p, &type_paths, !stroke, cmd)?;
        let first_index = type_paths.first().and_then(|id| rows.get(id).copied()).flatten();
        if p.get("typePath").is_none() {
            super::typepath::note_frame_edit(s, p, first_index, Some(stroke));
        }
        super::typepath::edit(s, &type_paths, "Gradient", |ap, id, bounds| {
            let Some(&index) = rows.get(&id) else { return Ok(()) };
            let bounds =
                if stroke { ap.stroke_at(index).map(|st| st.paint_bounds(bounds)) } else { Some(bounds) }.ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
            let paint = if stroke { ap.stroke_at_mut(index).map(|st| &mut st.paint) } else { ap.fill_at_mut(index).map(|f| &mut f.paint) };
            let shown = shown_source.is_some_and(|(sid, _)| sid == id);
            apply(paint.ok_or_else(|| bad(cmd, NOT_FREEFORM))?, bounds, Affine::IDENTITY, true, shown)
        })?;
        let result = first.ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
        if let Some(paint) = super::typepath::first_paint(s, &type_paths, stroke, first_index) {
            s.remember_paint(&paint);
        }
        return Ok((result, shows_edited));
    }
    let of = super::appearance::reference_of(s, p, &ids, item, cmd)?;
    let shown_at = super::appearance::first_edited(s, item, of, &ids);
    edit_items(s, &ids, item, of, cmd, "Gradient", !stroke, |n, index| {
        if index.is_none()
            && let NodeKind::Text(t) = &mut n.kind
        {
            let (xf, lb) = (t.xf, t.local_bounds());
            if xf.determinant().abs() < 1e-12 {
                return Err(bad(cmd, "the type object is flattened to nothing"));
            }
            let shown = shown_source.is_some_and(|(sid, _)| sid == n.id);
            let mut run_shown = false;
            for r in t.proxy_runs_mut() {
                let (paint, b) = run_paint_mut(r, stroke, lb);
                let shown = shown && !run_shown;
                run_shown = true;
                apply(paint, b, xf, true, shown)?;
            }
            return Ok(());
        }
        let b = item_paint_bounds(n, index, !stroke).ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
        let paint =
            if stroke { n.appearance.stroke_at_mut(index).map(|l| &mut l.paint) } else { n.appearance.fill_at_mut(index).map(|l| &mut l.paint) };
        let shown = shown_source.is_some_and(|(sid, _)| sid == n.id);
        apply(paint.ok_or_else(|| bad(cmd, NOT_FREEFORM))?, b, Affine::IDENTITY, true, shown)
    })?;
    let r = first.ok_or_else(|| bad(cmd, NOT_FREEFORM))?;
    // The edited gradient is the last one used (`paint.lastGradient`).
    let shown = shown_at.and_then(|(id, item)| {
        s.doc().ok()?.doc.node(id).map(|n| super::paint::proxy_paint(n, stroke, item.resolve(&n.appearance, !stroke, cmd).ok().flatten()))
    });
    if let Some(p) = shown {
        s.remember_paint(&p);
    }
    Ok((r, shows_edited))
}

#[derive(Clone, Copy)]
struct PointIndex {
    index: usize,
    tag: u64,
}

impl PointIndex {
    fn of(index: usize, tag: u64) -> Self {
        Self { index, tag }
    }

    fn in_paint(self, freeform: &Freeform) -> std::result::Result<usize, String> {
        if self.tag == 0 {
            check_index(freeform, self.index)?;
            return Ok(self.index);
        }
        freeform
            .points
            .iter()
            .position(|point| point.selection_tag == self.tag)
            .ok_or_else(|| "the selected point is missing from the gradient".into())
    }
}

/// A copied point can retain the tag in memory. Bind the mark to its original subjects, which
/// also lets Undo restore it together with that selection, across ordinary art and text frames.
fn selection_scope(s: &Session) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    s.active()?.selection.subjects().hash(&mut hasher);
    Some(hasher.finish())
}

fn mark_for_owner(s: &Session, owner: StopOwner) -> Option<PointIndex> {
    let (index, held) = s.freeform_point?;
    if held.with_freeform_mark(None) != owner {
        return None;
    }
    let tag = match held.freeform_mark() {
        Some((tag, scope)) if selection_scope(s) == Some(scope) => tag,
        Some(_) => return None,
        None => 0,
    };
    Some(PointIndex::of(index, tag))
}

fn names_objects(p: &Value) -> bool {
    ["ids", "id", "typePath"].iter().any(|key| p.get(*key).is_some_and(|value| !value.is_null()))
}

/// The literal `index` param, else the selected point in each paint.
fn point_index(s: &Session, p: &Value, cmd: &str) -> Result<PointIndex> {
    match p.get("index") {
        Some(v) => v.as_u64().map(|i| PointIndex::of(index(i), 0)).ok_or_else(|| bad(cmd, "`index` must be a point index")),
        None => {
            let item = super::gradient::gradient_item_target(s, p, cmd)?;
            let recorded = super::typepath::recorded_targets(s, p, cmd)?;
            let stroke = super::gradient::gradient_edits_stroke_with_replay_targets(s, p, item, cmd, recorded.as_deref().unwrap_or_default())?;
            let owner = point_owner(s, p, cmd, !stroke)?;
            mark_for_owner(s, owner)
                .filter(|mark| mark.tag == 0 || !names_objects(p))
                .ok_or_else(|| bad(cmd, "no point selected for these targets (give `index`)"))
        }
    }
}

fn check_index(f: &Freeform, i: usize) -> std::result::Result<(), String> {
    if i < f.points.len() { Ok(()) } else { Err(format!("no point {i} (the gradient has {})", f.points.len())) }
}

/// The point of `f` at document position `at` (within 1e-4 in paint space), preferring `prefer`
/// when several share the place; ties otherwise take the lower index.
fn point_near(f: &Freeform, at: Point, to_paint: Affine, prefer: Option<usize>) -> Option<usize> {
    let at = to_paint * at;
    let mut best: Option<(usize, f64)> = None;
    for (i, point) in f.points.iter().enumerate() {
        let d = point.at.distance(at);
        if d > 1e-4 {
            continue;
        }
        if Some(i) == prefer {
            return Some(i);
        }
        if best.is_none_or(|(j, bd)| d < bd || (d == bd && i < j)) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

fn line_from_prev(f: &Freeform, from: usize, prev_at: Point, to_paint: Affine) -> Option<usize> {
    let at = to_paint * prev_at;
    let there = |i: usize| f.points.get(i).is_some_and(|p| p.at.distance(at) <= 1e-4);
    f.lines
        .iter()
        .position(|l| matches!(l.as_slice(), [a, b, ..] if *a == from && there(*b)) || matches!(l.as_slice(), [.., b, a] if *a == from && there(*b)))
}

fn add_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.addPoint";
    let item = super::gradient::gradient_item_target(s, p, C)?;
    let recorded = super::typepath::recorded_targets(s, p, C)?;
    let stroke = super::gradient::gradient_edits_stroke_with_replay_targets(s, p, item, C, recorded.as_deref().unwrap_or_default())?;
    let owner = point_owner(s, p, C, !stroke)?;
    let at = point_param(p, "at").ok_or_else(|| {
        let message = if p.get("at").is_none() { "missing `at` [x, y]" } else { "`at` must be [x, y]" };
        bad(C, message)
    })?;
    let line_index = index_opt(p, "lineIndex", C)?;
    if line_index.is_some() && p.get("line") != Some(&Value::Bool(true)) {
        return Err(bad(C, "`lineIndex` needs `line: true`"));
    }
    let from_point = index_opt(p, "from", C)?;
    if from_point.is_some() && p.get("line") != Some(&Value::Bool(true)) {
        return Err(bad(C, "`from` needs `line: true`"));
    }
    let from_at = p.get("fromAt").map(|_| point_param(p, "fromAt").ok_or_else(|| bad(C, "`fromAt` must be [x, y]"))).transpose()?;
    if from_at.is_some() && p.get("line") != Some(&Value::Bool(true)) {
        return Err(bad(C, "`fromAt` needs `line: true`"));
    }
    let prev_at = p.get("prevAt").map(|_| point_param(p, "prevAt").ok_or_else(|| bad(C, "`prevAt` must be [x, y]"))).transpose()?;
    if prev_at.is_some() && p.get("line") != Some(&Value::Bool(true)) {
        return Err(bad(C, "`prevAt` needs `line: true`"));
    }
    let new_line = p.get("newLine").map(|v| v.as_bool().ok_or_else(|| bad(C, "`newLine` must be true or false"))).transpose()?.unwrap_or(false);
    if new_line {
        if p.get("line") != Some(&Value::Bool(true)) {
            return Err(bad(C, "`newLine` needs `line: true`"));
        }
        if line_index.is_some() {
            return Err(bad(C, "`lineIndex` cannot be used with `newLine`"));
        }
        if prev_at.is_some() {
            return Err(bad(C, "`prevAt` cannot be used with `newLine`"));
        }
    }
    let join = match p.get("line") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) if from_at.is_some() => None,
        Some(Value::Bool(true)) => match from_point {
            Some(i) => Some(PointIndex::of(i, 0)),
            None => match mark_for_owner(s, owner).filter(|mark| mark.tag == 0 || !names_objects(p)) {
                Some(mark) => Some(mark),
                None if line_index.is_none() && is_reading_saved_step() => None,
                None => return Err(bad(C, "`line: true` needs a selected point or `from`")),
            },
        },
        _ => return Err(bad(C, "`line` must be true or false")),
    };
    super::paint::check_keep_model(p, C)?;
    let fields = point_fields(s, p, C)?;
    static NEXT_TAG: AtomicU64 = AtomicU64::new(1);
    let tag = NEXT_TAG.fetch_add(1, Ordering::Relaxed);
    let mut paints = 0;
    let index = edit(s, p, C, |f, sp| {
        let from = if let Some(at) = from_at {
            // Each gradient finds its own start point by position; one without it keeps the new
            // point unjoined.
            point_near(f, at, sp.to_paint, from_point)
        } else {
            match join {
                Some(selected) => match selected.in_paint(f) {
                    Ok(from) => Some(from),
                    Err(e) if line_index.is_some() || from_point.is_some() => return Err(e),
                    Err(_) => None,
                },
                None => None,
            }
        };
        let q = sp.to_paint * at;
        let (color, opacity) = f.sample(q, sp.scale);
        let mut pt = FreeformPoint { opacity, selection_tag: tag, ..FreeformPoint::new(q, color) };
        fields.write(&mut pt, sp.to_paint);
        if let Some(l) = line_index
            && l >= f.lines.len()
        {
            return Err(format!("no line {l} (the gradient has {})", f.lines.len()));
        }
        let i = f.add_point(pt);
        paints += 1;
        if let Some(from) = from {
            let line_idx = line_index.or_else(|| prev_at.and_then(|pt| line_from_prev(f, from, pt, sp.to_paint)));
            let connected = if new_line { f.add_line(vec![from, i]).ok() } else { f.connect_on(from, i, line_idx) };
            if connected.is_none() {
                return Err(format!("no point {from}"));
            }
        }
        Ok(i)
    })?;
    let scope = if paints > 1 && !names_objects(p) { selection_scope(s) } else { None };
    s.select_freeform_point(Some(index), owner.with_freeform_mark(scope.map(|scope| (tag, scope))));
    Ok(json!({ "index": index }))
}

/// Bind an omitted point index to the displayed frame and row before editing.
fn implicit_point_params(s: &Session, p: &Value, cmd: &str) -> Result<Value> {
    let mut params = p.clone();
    let recorded = s.replaying() && p.get("recordedTypePath").is_some();
    if p.get("index").is_none() && p.get("typePath").is_none() && !recorded {
        let kind = super::paint::tool_gradient_kind(s, p, cmd)?;
        if super::paint::for_tool(s, p, kind) {
            return Ok(params);
        }
        let item = super::gradient::gradient_item_target(s, p, cmd)?;
        let stroke = super::gradient::gradient_edits_stroke(s, p, item, cmd)?;
        let owner = point_owner(s, p, cmd, !stroke)?;
        if let Some((id, row)) = owner.type_path_target()
            && mark_for_owner(s, owner).is_none_or(|mark| mark.tag == 0)
        {
            params["typePath"] = json!(id.0);
            params["item"] = json!(row);
        }
    }
    Ok(params)
}

/// Keep point `i` of the displayed frame's row as the target of the saved step: the one selected
/// frame, or with several selected the one at the same place in the selection.
fn note_point_edit(s: &mut Session, p: &Value, i: usize, cmd: &str) -> Result<()> {
    let Some(ids) = super::typepath::replayable_frames(s) else { return Ok(()) };
    let several = ids.len() > 1;
    let Some(at) = ids.iter().position(|id| p["typePath"] == id.0) else { return Ok(()) };
    if several {
        s.note_journal("recordedTypePathAt", json!(at));
    } else {
        s.note_journal("recordedSingleTypePath", Value::Bool(true));
    }
    s.note_journal("recordedTypePath", Value::Bool(true));
    s.note_journal("index", json!(i));
    s.note_journal("item", p["item"].clone());
    let item = super::gradient::gradient_item_target(s, p, cmd)?;
    let stroke = super::gradient::gradient_edits_stroke(s, p, item, cmd)?;
    s.note_journal("stroke", json!(stroke));
    Ok(())
}

fn set_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.setPoint";
    let implicit_frame = p.get("typePath").is_none();
    let params = implicit_point_params(s, p, C)?;
    let p = &params;
    let i = point_index(s, p, C)?;
    if implicit_frame && p.get("typePath").is_some() {
        note_point_edit(s, p, i.index, C)?;
    }
    super::paint::check_keep_model(p, C)?;
    let mode = super::gradient::color_mode(p).map_err(|e| bad(C, e))?;
    if mode.is_some() && p.get("color").is_some() {
        return Err(bad(C, "`colorMode` cannot be combined with color"));
    }
    let fields = point_fields(s, p, C)?;
    let edited = edit(s, p, C, |f, sp| {
        let i = i.in_paint(f)?;
        fields.write(&mut f.points[i], sp.to_paint);
        if let Some(mode) = mode {
            f.points[i].color = super::gradient::convert_color_mode(f.points[i].color, mode);
        }
        Ok(i)
    })?;
    Ok(json!({ "index": edited }))
}

fn delete_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.deletePoint";
    let implicit_frame = p.get("typePath").is_none();
    let params = implicit_point_params(s, p, C)?;
    let p = &params;
    let i = point_index(s, p, C)?;
    if implicit_frame && p.get("typePath").is_some() {
        note_point_edit(s, p, i.index, C)?;
    }
    let selected = s.freeform_point;
    let saved = s.press_point;
    let outside = !s.in_tool_actions && !s.previewing;
    let held = if outside { s.held_removed_point().and_then(|removed| *removed) } else { None };
    let count = |point: Option<(usize, StopOwner)>| point.and_then(|(_, owner)| owner.freeform_point_count(s));
    let selected_count = count(selected);
    let saved_count = if outside { count(saved.flatten()) } else { None };
    let held_count = count(held.and_then(|removed| removed.before));
    let removed = edit(s, p, C, |f, _| {
        let i = i.in_paint(f)?;
        if f.remove_point(i) { Ok(i) } else { Err("a freeform gradient keeps at least one point".into()) }
    })?;
    // The points after it moved down one.
    let after_delete = |j: usize| match j.cmp(&i.index) {
        std::cmp::Ordering::Less => Some(j),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(j - 1),
    };
    // A preview may have cleared only the visible mark. Explicit targets can edit another
    // object, proxy or appearance row: adjust each mark only when its own paint lost a point.
    let adjust = |point: Option<(usize, StopOwner)>, before: Option<usize>| {
        point.and_then(|(j, owner)| {
            if let Some((tag, _)) = owner.freeform_mark() {
                let index = owner.freeform_points(s)?.points.iter().position(|point| point.selection_tag == tag);
                index.map(|index| (index, owner))
            } else if before.zip(owner.freeform_point_count(s)).is_some_and(|(before, after)| after < before) {
                after_delete(j).map(|j| (j, owner))
            } else {
                Some((j, owner))
            }
        })
    };
    let after = adjust(selected, selected_count);
    let saved = if outside { saved.map(|point| adjust(point, saved_count)) } else { saved };
    // The interaction set aside for this command brings its point back at the index it has now.
    let held = held.map(|removed| PreviewPointSelection {
        before: adjust(removed.before, held_count),
        after: if removed.after == selected { after } else { removed.after },
    });
    s.freeform_point = after;
    s.press_point = saved;
    if held.is_some()
        && let Some(removed) = s.held_removed_point()
    {
        *removed = held;
    }
    if s.previewing
        && let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut())
    {
        let before = it.preview_removed_point.map_or(selected, |removed| removed.before);
        it.preview_removed_point = Some(PreviewPointSelection { before, after });
    }
    Ok(json!({ "index": removed }))
}

fn add_line(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.addLine";
    let points = p.get("points").and_then(point_indices).ok_or_else(|| bad(C, "`points` must be an array of point indices"))?;
    let line = edit(s, p, C, |f, _| f.add_line(points.clone()))?;
    Ok(json!({ "line": line }))
}

fn connect_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.connectPoints";
    let item = super::gradient::gradient_item_target(s, p, C)?;
    let stroke = super::gradient::gradient_edits_stroke(s, p, item, C)?;
    let owner = point_owner(s, p, C, !stroke)?;
    let from_param = index_opt(p, "from", C)?;
    let from_mark = match from_param {
        Some(i) => Some(PointIndex::of(i, 0)),
        None => mark_for_owner(s, owner).filter(|mark| mark.tag == 0 || !names_objects(p)),
    };
    let to = index_param(p, "to", C)?;
    let line_index = index_opt(p, "line", C)?;
    let from_at = p.get("fromAt").map(|_| point_param(p, "fromAt").ok_or_else(|| bad(C, "`fromAt` must be [x, y]"))).transpose()?;
    let to_at = p.get("toAt").map(|_| point_param(p, "toAt").ok_or_else(|| bad(C, "`toAt` must be [x, y]"))).transpose()?;
    if from_at.is_some() != to_at.is_some() {
        return Err(bad(C, "`fromAt` and `toAt` must be given together"));
    }
    let prev_at = p.get("prevAt").map(|_| point_param(p, "prevAt").ok_or_else(|| bad(C, "`prevAt` must be [x, y]"))).transpose()?;
    let new_line = p.get("newLine").map(|v| v.as_bool().ok_or_else(|| bad(C, "`newLine` must be true or false"))).transpose()?.unwrap_or(false);
    if new_line {
        if line_index.is_some() {
            return Err(bad(C, "`line` cannot be used with `newLine`"));
        }
        if prev_at.is_some() {
            return Err(bad(C, "`prevAt` cannot be used with `newLine`"));
        }
    }
    let mut matched = false;
    let mut changed_any: Option<(usize, usize)> = None;
    let mut matched_any: Option<(usize, usize)> = None;
    let mut changed_shown: Option<(usize, usize)> = None;
    let (_first, _shown) = edit_tracked(s, p, C, |f, sp, shown| {
        // The tool names its endpoints in document coordinates too, since each gradient a point
        // was added to can have it at another index: find the points of this gradient there,
        // preferring the given index when points share the place. A gradient that lacks one of
        // the two points is left as it is; an error is returned only when no gradient has both.
        let (from, to) = match (from_at, to_at) {
            (Some(from_at), Some(to_at)) => {
                let Some(from) = point_near(f, from_at, sp.to_paint, from_param) else {
                    return Ok((0, 0));
                };
                let Some(to) = point_near(f, to_at, sp.to_paint, Some(to)) else {
                    return Ok((0, 0));
                };
                (from, to)
            }
            _ => {
                let from = from_mark.ok_or_else(|| "missing `from` (or select a point)".to_string())?.in_paint(f)?;
                check_index(f, to)?;
                (from, to)
            }
        };
        matched = true;
        if let Some(l) = line_index
            && l >= f.lines.len()
        {
            return Err(format!("no line {l} (the gradient has {})", f.lines.len()));
        }
        let before = f.lines.clone();
        let line_idx = line_index.or_else(|| prev_at.and_then(|pt| line_from_prev(f, from, pt, sp.to_paint)));
        let line = if new_line {
            f.add_line(vec![from, to]).map_err(|_| "a line can't run from a point to itself".to_string())?
        } else {
            f.connect_on(from, to, line_idx).ok_or_else(|| "a line can't run from a point to itself".to_string())?
        };
        matched_any.get_or_insert((line, to));
        if f.lines != before {
            changed_any.get_or_insert((line, to));
            if shown {
                changed_shown.get_or_insert((line, to));
            }
        }
        Ok((line, to))
    })?;
    if !matched {
        return Err(bad(C, "no edited gradient has both `fromAt` and `toAt`"));
    }
    let (line, selected) = changed_shown.or(changed_any).or(matched_any).ok_or_else(|| bad(C, "no edited gradient has both `fromAt` and `toAt`"))?;
    if changed_shown.is_some() {
        s.select_freeform_point(Some(selected), owner);
    }
    Ok(json!({ "line": line }))
}

fn split_line(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.splitLine";
    let item = super::gradient::gradient_item_target(s, p, C)?;
    let stroke = super::gradient::gradient_edits_stroke(s, p, item, C)?;
    let owner = point_owner(s, p, C, !stroke)?;
    let line = index_param(p, "line", C)?;
    let segment = index_param(p, "segment", C)?;
    let t = number_or(p, "t", 0.5, C)?;
    // A saved step takes the nearest end, as when it was recorded.
    if !(0.0..=1.0).contains(&t) && !is_reading_saved_step() {
        return Err(bad(C, format!("`t` must be from 0 to 1, not {t}")));
    }
    let index = edit(s, p, C, |f, _| f.split_line(line, segment, t).ok_or_else(|| format!("no segment {segment} on line {line}")))?;
    s.select_freeform_point(Some(index), owner);
    Ok(json!({ "index": index }))
}

fn select_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.selectPoint";
    let owner = point_owner(s, p, C, s.fill_active)?;
    let index = match p.get("index") {
        None => return Err(bad(C, "missing `index` (a point index, or null to clear)")),
        Some(Value::Null) => None,
        Some(v) => {
            let i = v.as_u64().map(index).ok_or_else(|| bad(C, "`index` must be a whole number or null"))?;
            let named = if p.get("typePath").is_some() {
                let (id, item) = owner.type_path_target().ok_or_else(|| bad(C, NOT_FREEFORM))?;
                let shape =
                    super::typepath::shape_of(s.doc()?.doc.node(id).ok_or(super::EngineError::NoNode(id))?).ok_or_else(|| bad(C, NOT_FREEFORM))?;
                Some(shape.proxy_freeform(!s.fill_active, item).ok_or_else(|| bad(C, NOT_FREEFORM))?)
            } else {
                None
            };
            let (f, _) = named.or_else(|| s.proxy_freeform(!s.fill_active)).ok_or_else(|| bad(C, no_proxy_freeform(s, !s.fill_active)))?;
            check_index(&f, i).map_err(|e| bad(C, e))?;
            Some(i)
        }
    };
    s.select_freeform_point(index, owner);
    Ok(json!({ "index": index }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.freeform.get";
    let stroke = switch_or(p, "stroke", !s.fill_active, C)?;
    let (f, _) = s.proxy_freeform(stroke).ok_or_else(|| bad(C, no_proxy_freeform(s, stroke)))?;
    let selected = if stroke != s.fill_active { s.selected_freeform_point().filter(|i| *i < f.points.len()) } else { None };
    let mut v = vectorcraft_tools::params::freeform_json(&f);
    v["selected"] = json!(selected);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_freeform_point_fields_name_the_point_and_field() {
        for field in ["opacity", "spread"] {
            let mut value = json!({"points": [
                {"at": [0, 0], "color": "#ff0000"},
                {"at": [50, 0], "color": "#00ff00"}
            ]});
            value["points"][1][field] = json!("half");
            assert_eq!(parse_freeform(&value).unwrap_err(), format!("freeform point 1: `{field}` must be a number"));
        }
    }

    /// A line with an index that isn't a point's is refused, not shortened to the indices that are.
    #[test]
    fn malformed_freeform_lines_are_not_silently_shortened() {
        let points = json!([
            {"at": [0, 0], "color": "#ff0000"},
            {"at": [50, 0], "color": "#00ff00"},
            {"at": [100, 0], "color": "#0000ff"}
        ]);
        for lines in [json!([[0, "broken", 2]]), json!([[0, -1, 2]]), json!([[0, 1.5, 2]]), json!([{"points": [0, 1]}]), json!("not an array")] {
            let value = json!({"points": points, "lines": lines, "mode": "lines"});
            assert!(parse_freeform(&value).is_err(), "invalid lines accepted: {value}");
        }
        let good = parse_freeform(&json!({"points": points, "lines": [[0, 1, 2]], "mode": "lines"})).unwrap();
        assert_eq!(good.lines, vec![vec![0, 1, 2]]);
    }
}
