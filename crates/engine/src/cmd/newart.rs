//! The new-art template: what the next object drawn looks like.
//!
//! The fill and stroke proxies (`Session::paint`) give new art its paints and stroke weight; the
//! template ([`PaintDefaults::appearance`]) gives it the rest: the Stroke panel's options (set by
//! `stroke.set` whatever is selected), a graphic style clicked with nothing selected (more fills
//! and strokes, effects, opacity and blend mode, and the link to the style) or, with the Appearance
//! panel's New Art Has Basic Appearance off, the whole appearance of the last selection. With the
//! option on (the default) an inherited appearance gives new art nothing (it is kept for when the
//! option goes off again), and a change of selection loads only the proxies. `paint.default` resets it, and
//! `appearance.setNewArt` sets its fill, stroke and stroke options whatever is selected.
//!
//! A document whose Default Graphic Style no longer has the shipped look (a New Document profile
//! redefined it) gives the reset that style's fills, strokes and effects instead. `file.new` and
//! `file.newFromTemplate` reset new art too, so the documents they make start with their own default
//! look. Opening a file, switching documents and `edit.newDocumentFromState` keep the current look,
//! except that the default white fill and black stroke, while no other paint has been chosen since
//! the last reset, take the color mode of the document that comes to the front.
//!
//! The proxies and the template keep no paint of a pattern that the document in front lacks
//! ([`Session::settle_new_art_patterns`]).

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, GradientGeom, Paint, cms};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, DEFAULT_GRAPHIC_STYLE, Document, FillLayer, GraphicStyle, Node, NodeId, NodeKind, StrokeLayer,
};
pub(crate) use vectorcraft_engine_art::default_black;
use vectorcraft_tools::builder::same_lp_paint;
use vectorcraft_tools::{PaintDefaults, SwatchPlace, SwatchPlaces};

/// The object new art takes its appearance from, with that appearance
/// ([`Session::new_art_source`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NewArtSource {
    doc: u64,
    id: vectorcraft_doc::NodeId,
    appearance: Appearance,
    opacity: f32,
    blend: BlendMode,
    style: Option<String>,
}

/// A paint of the selection as the fill or stroke for new art ([`Session::selected_choice`]).
enum SelectedChoice {
    /// A current swatch, which lies on the selected object as it lies on new art.
    Swatch(Paint, SwatchPlace),
    /// Any other paint, with the place of the current one when the active tool paints with it.
    Shown(Paint, Option<SwatchPlace>),
}

use super::gradient::{item_paint_bounds, new_art_paint_on, unplaced};
use super::paint::SelectionPaints;
use super::{CommandSpec, Result, Session, always, bad, cmd, switch_or};
use crate::doc_state::{SelectionRecord, objects_only};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "appearance.setNewArtBasic",
            "New Art Has Basic Appearance",
            ["Window", "Appearance"],
            None,
            "{on?: bool (omitted: toggle)} the Appearance panel option (the preference newArtBasic, on by default): on, new art takes one fill and stroke (with the Stroke panel's options set for new art, and none of the options of a stroke taken from a selection while the option was off), the fill, stroke and weight the selection shares when it last changed; off, the whole appearance of the last selected object (every fill, stroke and effect, opacity and blend mode), except a dot as path.freehand with dot: true draws it, which leaves it as it was → {on}",
            always,
            set_basic
        ),
        cmd!(
            query "appearance.newArt",
            "New Art Appearance",
            [],
            None,
            "{} what the next object drawn gets → {basic: New Art Has Basic Appearance, appearance: {items, effects} (the model's JSON; placed gradients relative to the unit box), opacity: 0..100, blend, graphicStyle: the style it is linked to or null, inherited: whether the whole appearance was taken from the last selection, with any stroke options set for new art since (false while basic is true)}",
            always,
            describe
        ),
        cmd!(
            "appearance.setNewArt",
            "Set New Art Appearance",
            [],
            None,
            "{fill?: {color?, none?, swatch?, tint?, pattern?, patternMatrix?, gradient?, keepModel?} (a paint as paint.setFill takes it), stroke?: (a paint, as fill), weight?: 0..1000 pt, cap?: butt|round|square, join?: miter|round|bevel, miterLimit?: 1..500, dash?: [lengths, each 0..1000000 pt, at most 64, not all 0]|null (null: a solid line), dashOffset?: -1000000..1000000 pt (with a dash pattern), fillOverprint?: bool, strokeOverprint?: bool} set the fill, stroke and stroke options the next object drawn gets, whatever is selected: the selection and its art, the active proxy and the recent colors stay as they are. Without `weight` the stored stroke weight stays; a stroke painted on new art without one gets 1 pt only when that stored weight is 0. A bad value is an error with nothing changed, and so is any change while New Art Has Basic Appearance is off and an object is selected (new art takes that object's appearance then) → {changed: whether the next object drawn looks different}",
            always,
            set_new_art
        ),
    ]
}

/// The most dash and gap lengths `appearance.setNewArt` takes.
const MAX_DASHES: usize = 64;
/// The settings a `fill` or `stroke` paint of `appearance.setNewArt` takes.
const PAINT_KEYS: [&str; 8] = ["color", "none", "swatch", "tint", "pattern", "patternMatrix", "gradient", "keepModel"];
/// The largest dash, gap or dash offset `appearance.setNewArt` takes, in points.
const MAX_DASH_LENGTH: f64 = 1_000_000.0;

/// What [`dash_fault`] finds wrong with a list of dash and gap lengths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DashFault {
    /// More than [`MAX_DASHES`] lengths.
    TooMany,
    /// A length that is not a number from 0 to [`MAX_DASH_LENGTH`].
    OutOfRange,
    /// Lengths that are all 0.
    AllZero,
}

/// What is wrong with the dash and gap lengths `lengths`, which `appearance.setNewArt` and the
/// scripts' `strokeDashes` and `defaultStrokeDashes` check the same way; `None` when they are good.
/// An empty list (a solid line) is good.
pub(crate) fn dash_fault(lengths: &[f64]) -> Option<DashFault> {
    if lengths.len() > MAX_DASHES {
        Some(DashFault::TooMany)
    } else if !lengths.iter().all(|n| n.is_finite() && (0.0..=MAX_DASH_LENGTH).contains(n)) {
        Some(DashFault::OutOfRange)
    } else if !lengths.is_empty() && lengths.iter().all(|n| *n == 0.0) {
        Some(DashFault::AllZero)
    } else {
        None
    }
}

/// `c` as `appearance.setNewArt` stores it without `keepModel`: an RGB color in the color mode of
/// the document in front.
pub(crate) fn stored_color(s: &Session, c: vectorcraft_color::Color) -> vectorcraft_color::Color {
    super::paint::new_color(s, &json!({}), c)
}

/// `c` as a paint command without `keepModel` stores it in `d`: an RGB color in a CMYK document
/// becomes CMYK through the document's own color settings ([`super::colormgmt::doc_cms`]).
pub(crate) fn stored_color_in(d: &vectorcraft_doc::Document, c: vectorcraft_color::Color) -> vectorcraft_color::Color {
    super::paint::stored_color(super::paint::StoreIn::document(d).as_ref(), c)
}

/// `appearance.setNewArt`: new art's fill, stroke and stroke options, every value checked before
/// anything changes.
fn set_new_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "appearance.setNewArt";
    // The paint given, and whether it is a swatch.
    let paint = |key: &str, fill: bool| -> Result<Option<(Paint, bool)>> {
        let Some(v) = p.get(key) else { return Ok(None) };
        if !v.is_object() {
            return Err(bad(C, format!("{key} must be a paint object (color, none, swatch, pattern or gradient), got {v}")));
        }
        if let Some(k) = v.as_object().and_then(|o| o.keys().find(|k| !PAINT_KEYS.contains(&k.as_str()))) {
            return Err(bad(C, format!("{key}: unknown setting `{k}` (a paint takes {})", PAINT_KEYS.join(", "))));
        }
        // [`super::paint::paint_from`] refuses any paint next to a pattern, as the other paint commands do.
        if v.get("pattern").is_none_or(Value::is_null) && super::paint::named_paint_count(v) > 1 {
            return Err(bad(C, format!("{key}: give one of `swatch`, `gradient` and `pattern`")));
        }
        if v.get("swatch").is_some_and(|w| !w.is_string()) {
            return Err(bad(C, format!("{key}: `swatch` must be a swatch name")));
        }
        let pattern_only = |name: &str| s.doc().is_ok_and(|st| st.doc.swatch(name).is_none() && st.doc.pattern(name).is_some());
        if v.get("tint").is_some() && v.get("swatch").and_then(Value::as_str).is_none_or(pattern_only) {
            return Err(bad(C, format!("{key}: `tint` goes with a global or spot `swatch`")));
        }
        let given = super::paint::paint_from(s, v)?.ok_or_else(|| bad(C, format!("{key}: give color, none, swatch, pattern or gradient")))?;
        if !fill && matches!(&given, Paint::Gradient(g) if g.gradient.dither) && v.get("swatch").and_then(Value::as_str).is_none() {
            return Err(bad(C, "`dither` applies to gradient fills"));
        }
        Ok(Some((given, super::paint::names_swatch(v))))
    };
    let (fill, stroke) = (paint("fill", true)?, paint("stroke", false)?);
    let number = |key: &str, min: f64, max: f64| -> Result<()> {
        match p.get(key) {
            None => Ok(()),
            Some(v) if v.as_f64().is_some_and(|n| n.is_finite() && (min..=max).contains(&n)) => Ok(()),
            Some(v) => Err(bad(C, format!("{key} must be a number from {min} to {max}, got {v}"))),
        }
    };
    number("weight", 0.0, 1000.0)?;
    number("miterLimit", 1.0, 500.0)?;
    number("dashOffset", -MAX_DASH_LENGTH, MAX_DASH_LENGTH)?;
    for key in ["cap", "join"] {
        if p.get(key).is_some_and(|v| !v.is_string()) {
            return Err(bad(C, format!("{key} must be a name")));
        }
    }
    match p.get("dash") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) if a.len() > MAX_DASHES => return Err(bad(C, format!("dash takes at most {MAX_DASHES} lengths"))),
        Some(Value::Array(a)) => {
            let lengths: Option<Vec<f64>> = a.iter().map(Value::as_f64).collect();
            match lengths.map_or(Some(DashFault::OutOfRange), |l| dash_fault(&l)) {
                None => {}
                Some(DashFault::TooMany) => return Err(bad(C, format!("dash takes at most {MAX_DASHES} lengths"))),
                Some(DashFault::OutOfRange) => return Err(bad(C, format!("each dash length must be a number from 0 to {MAX_DASH_LENGTH}"))),
                Some(DashFault::AllZero) => return Err(bad(C, "dash needs a length that is not 0")),
            }
        }
        Some(v) => return Err(bad(C, format!("dash must be a list of lengths or null, got {v}"))),
    }
    let flag = |key: &str| -> Result<Option<bool>> {
        p.get(key).map(|v| v.as_bool().ok_or_else(|| bad(C, format!("{key} must be true or false, got {v}")))).transpose()
    };
    let (fill_overprint, stroke_overprint) = (flag("fillOverprint")?, flag("strokeOverprint")?);
    let options: serde_json::Map<String, Value> =
        ["weight", "cap", "join", "miterLimit", "dash", "dashOffset"].iter().filter_map(|k| Some((k.to_string(), p.get(*k)?.clone()))).collect();
    let change = super::stroke::StrokeChange::parse(&Value::Object(options), C)?;
    let dashed = match p.get("dash") {
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => false,
        None => s.new_art().stroke().is_some_and(|st| st.dash.is_some()),
    };
    if p.get("dashOffset").and_then(Value::as_f64).is_some_and(|o| o != 0.0) && !dashed {
        return Err(bad(C, "dashOffset needs a dash pattern"));
    }
    let nothing = fill.is_none() && stroke.is_none() && change.is_empty() && fill_overprint.is_none() && stroke_overprint.is_none();
    if !nothing
        && !s.prefs.new_art_basic
        && !(s.tool_paints(false) && s.tool_paints(true))
        && s.active().is_some_and(|st| !st.selection.subjects().is_empty())
    {
        return Err(bad(
            C,
            "with New Art Has Basic Appearance off, new art takes the selected object's appearance: deselect it or turn the option on",
        ));
    }
    let look = |s: &Session| {
        let (opacity, blend, style) = s.new_art_transparency();
        (s.new_art(), opacity, blend, style.map(str::to_string))
    };
    let (before, was) = (s.paint.clone(), look(s));
    if let Some((f, swatch)) = fill {
        super::paint::choose_new_art(s, &f, swatch, true);
    }
    if let Some((st, swatch)) = stroke {
        if !st.is_none() && s.paint.stroke.is_none() && s.paint.stroke_width == 0.0 {
            s.paint.stroke_width = 1.0;
        }
        super::paint::choose_new_art(s, &st, swatch, false);
    }
    if let Some(w) = change.weight {
        s.choose_new_art_weight(w);
    }
    if !change.is_empty() {
        s.edit_new_art_stroke(|st| change.apply(st));
    }
    // The plain fill of a basic appearance has no overprint to turn off.
    if let Some(on) = fill_overprint.filter(|on| *on || !s.basic_only()) {
        let t = s.new_art_template_mut();
        if t.fill().is_none() {
            t.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
        }
        if let Some(f) = t.fill_mut() {
            f.overprint = on;
        }
    }
    if let Some(on) = stroke_overprint {
        s.edit_new_art_stroke(|st| st.overprint = on);
    }
    let changed = look(s) != was || s.paint.places != before.places;
    if changed {
        s.note_defaults_only();
    } else {
        // A fill or stroke given as it already was is chosen all the same: Redo puts no pattern over it.
        s.paint = PaintDefaults { patterns: std::mem::take(&mut s.paint.patterns), ..before };
    }
    Ok(json!({ "changed": changed }))
}

/// Whether `n` is a dot as a Paintbrush click draws it (`path.freehand` with `dot: true`): a path
/// of one open subpath of one zero-length segment without handles, with strokes as `dot: true`
/// leaves them: a round or square cap, and no dashes, width profile, arrowheads or brush.
fn is_dot(n: &Node) -> bool {
    let strokes = || n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st) } else { None });
    let dot_stroke = |st: &StrokeLayer| {
        st.cap != vectorcraft_doc::LineCap::Butt
            && st.dash.is_none()
            && st.profile.is_none()
            && st.start_arrow.is_none()
            && st.end_arrow.is_none()
            && st.brush.is_none()
            && st.brush_options.is_empty()
    };
    let dot_path = n.path_data().is_some_and(|pd| match pd.subpaths.as_slice() {
        [sp] if !sp.closed && sp.anchors.len() == 2 => {
            let at = sp.anchors[0].p;
            sp.anchors.iter().all(|a| [a.p, a.h_in, a.h_out].iter().all(|q| *q == at))
        }
        _ => false,
    });
    dot_path && strokes().next().is_some() && strokes().all(dot_stroke)
}

/// Whether the selection `sel` of `doc` gives new art no look: nothing is selected, or the first
/// selected object (or the compound that draws it) is a dot ([`is_dot`]).
fn gives_no_look(doc: &Document, sel: &vectorcraft_doc::Selection) -> bool {
    sel.is_empty() || sel.subjects().first().and_then(|id| doc.node(*id)).is_some_and(|n| is_dot(super::appearance_owner(doc, n)))
}

/// Paint `p` on the top fill (`fill`) or stroke of `ap`, creating it unless `p` is None. A paint
/// that only differs in where its gradient is placed keeps its place.
fn repaint(ap: &mut Appearance, fill: bool, p: Paint) {
    match ap.paint_at(None, fill) {
        Some(cur) if unplaced(cur) == p => {}
        Some(_) => {
            ap.set_paint_at(None, fill, p);
        }
        None if p.is_none() => {}
        None if fill => ap.set_fill(p),
        None => ap.set_stroke(p),
    }
}

/// `ap` with every gradient fitted to the art it lands on.
fn unplace_all(mut ap: Appearance) -> Appearance {
    for it in &mut ap.items {
        let p = it.paint_mut();
        *p = unplaced(p);
    }
    ap
}

/// The fills, strokes and effects new art takes from graphic style `g`, placed gradients relative
/// to the unit box.
fn style_look(g: &GraphicStyle) -> Appearance {
    if g.unit_box { g.appearance.clone() } else { unplace_all(g.appearance.clone()) }
}

/// How a new object looks ([`Session::new_art_look`]): its appearance and transparency and the
/// graphic style it is linked to.
pub(crate) struct NewArt {
    pub(crate) appearance: Appearance,
    opacity: f32,
    blend: BlendMode,
    style: Option<String>,
    /// Taken from a graphic style, linked to it or not (a style from another document is not).
    styled: bool,
    /// From the template: placed gradients are relative to the unit box.
    unit_box: bool,
    /// Where the current fill and the current stroke lie on the unit box with the shape their
    /// swatches give them ([`swatch_shape`]), while they are this look's top fill and stroke.
    fill_shape: Option<GradientGeom>,
    stroke_shape: Option<GradientGeom>,
}

/// Whether gradient `paint` is `placed` and lies where it does, up to rounding.
pub(super) fn lies_as(paint: &Paint, placed: &Paint) -> bool {
    let (Paint::Gradient(a), Paint::Gradient(b)) = (paint, placed) else { return paint == placed };
    let there = match (a.geom, b.geom) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            // The fixed part covers rounding at the edge of an infinite canvas, which art moved back
            // from there keeps.
            let near = 1e-6 * (1.0 + b.length());
            a.start.distance(b.start) <= near && a.end.distance(b.end) <= near
        }
        _ => false,
    };
    there && same_lp_paint(paint, placed)
}

/// The current fill and stroke that a path being drawn has as their swatches lie on it
/// ([`Session::swatch_fit`]).
pub(crate) struct SwatchFit {
    id: NodeId,
    fill: Option<Paint>,
    stroke: Option<Paint>,
}

impl SwatchFit {
    /// Lay them on the bounds the path has in `d` now, on the pixel grid when it is pixel-aligned.
    pub(crate) fn refit(&self, d: &mut Document) {
        if self.fill.is_none() && self.stroke.is_none() {
            return;
        }
        let Some(n) = d.node_mut(self.id) else { return };
        super::object::snap_if_aligned(n);
        for (fill, paint) in [(true, &self.fill), (false, &self.stroke)] {
            if let Some(paint) = paint {
                let bounds = item_paint_bounds(n, None, fill);
                n.appearance.set_paint_at(None, fill, new_art_paint_on(paint, bounds));
            }
        }
    }
}

/// `paint` as a new-art look's fill (`fill`) or stroke, and where it lies on the unit box when it is
/// the one of `defaults` and has the shape of a swatch ([`PaintDefaults::shown`]).
pub(crate) fn swatch_shape(defaults: &PaintDefaults, fill: bool, paint: Paint) -> (Paint, Option<GradientGeom>) {
    let current = if fill { &defaults.fill } else { &defaults.stroke };
    if !matches!(defaults.swatch_place(fill), Some(SwatchPlace::Gradient { .. })) || paint != *current {
        return (paint, None);
    }
    let shown = defaults.shown(fill);
    let shape = if let Paint::Gradient(g) = &shown { g.geom } else { None };
    (shown, shape)
}

impl NewArt {
    /// A plain look: `appearance`, full opacity, no link.
    pub(crate) fn plain(appearance: Appearance) -> Self {
        Self { appearance, opacity: 1.0, blend: BlendMode::Normal, style: None, styled: false, unit_box: false, fill_shape: None, stroke_shape: None }
    }

    /// A plain look with only a fill: `paint`, which is the fill (`fill`) or stroke of `defaults`
    /// with the shape its swatch gives it, or another paint.
    pub(crate) fn plain_fill(defaults: &PaintDefaults, fill: bool, paint: Paint, width: f64) -> Self {
        let (paint, fill_shape) = swatch_shape(defaults, fill, paint);
        Self { fill_shape, ..Self::plain(Appearance::basic(paint, Paint::None, width)) }
    }

    /// A plain look with only a stroke of weight `width`: `paint`, which is the stroke of `defaults`
    /// with the shape its swatch gives it, or another paint.
    pub(crate) fn plain_stroke(defaults: &PaintDefaults, paint: Paint, width: f64) -> Self {
        let (paint, stroke_shape) = swatch_shape(defaults, false, paint);
        Self { stroke_shape, ..Self::plain(Appearance::basic(Paint::None, paint, width)) }
    }

    /// Give an explicit paint its own placement when it matches the current swatch paint.
    pub(crate) fn keep_explicit_paint(&mut self, fill: bool, paint: Paint) {
        let shape = if fill { &mut self.fill_shape } else { &mut self.stroke_shape };
        if shape.take().is_some() {
            self.appearance.set_paint_at(None, fill, paint);
        }
    }

    /// Whether `n` has the top fill this look gives an object with its bounds.
    pub(crate) fn fills(&self, n: &Node) -> bool {
        let (own, given) = (n.appearance.fill_paint(), self.appearance.fill_paint());
        match self.fill_shape {
            None => own == given,
            Some(_) => lies_as(&own, &new_art_paint_on(&given, n.geometric_bounds())),
        }
    }

    /// Lay the current paint that is this look's fill on the bounds `n` has now; any other fill of
    /// `n` stays.
    pub(crate) fn fit_fill(&self, n: &mut Node) {
        if self.fill_shape.is_some() {
            super::object::snap_if_aligned(n);
            let paint = new_art_paint_on(&self.appearance.fill_paint(), n.geometric_bounds());
            n.appearance.set_paint_at(None, true, paint);
        }
    }

    /// Lay the current stroke that is this look's only paint ([`NewArt::plain_stroke`]) on the box of
    /// the top stroke `n` has now.
    pub(crate) fn fit_stroke(&self, n: &mut Node) {
        if self.stroke_shape.is_some() {
            super::object::snap_if_aligned(n);
            self.place_swatches(n);
        }
    }

    /// Give new object `n` (in `d`) this look: its placed gradients land relative to its bounds, and
    /// it links to the style, taking its isolate and knockout too (type keeps its own transparency
    /// unless the look is a graphic style's). A look that no longer matches the style's definition
    /// (the style was redefined after it was picked) is given unlinked ([`NewArt::linked_style`]).
    pub(crate) fn apply(&self, d: &mut vectorcraft_doc::Document, n: &mut Node) {
        self.place(n);
        if matches!(n.kind, NodeKind::Text(_)) && !self.styled {
            return;
        }
        (n.opacity, n.blend) = (self.opacity, self.blend);
        let style = self.linked_style(d);
        if let Some(g) = style.and_then(|i| d.graphic_styles.get(i)) {
            (n.isolate, n.knockout) = (g.isolate, g.knockout);
        }
        n.extras_mut().graphic_style = style.map(|i| d.graphic_style_id(i));
    }

    /// The opacity and blend mode a new object takes from this look ([`NewArt::apply`]).
    pub(crate) fn transparency(&self) -> (f32, BlendMode) {
        (self.opacity, self.blend)
    }

    /// The index in `d` of the graphic style this look links to: its style, while the style's
    /// fills, strokes, effects, opacity and blend mode are still the ones this look has.
    pub(crate) fn linked_style(&self, d: &Document) -> Option<usize> {
        let i = d.graphic_style_index(self.style.as_deref()?)?;
        let g = d.graphic_styles.get(i)?;
        ((g.opacity, g.blend) == (self.opacity, self.blend) && style_look(g).approx_eq(&self.appearance)).then_some(i)
    }

    /// Give `n` this look's appearance, its placed gradients relative to `n`'s bounds now. A current
    /// fill or stroke chosen as a swatch lies on them as `paint.setFill` and `paint.setStroke` place
    /// that swatch.
    pub(crate) fn place(&self, n: &mut Node) {
        n.appearance = self.appearance.clone().into();
        if self.places_gradients()
            && let Some(b) = n.geometric_bounds()
        {
            n.appearance.rebase_gradients(GraphicStyle::UNIT_BOX, b);
        }
        self.place_swatches(n);
    }

    /// Turn on the pixel-aligned property of new object `n` as `align_new_object` does. The current
    /// gradients with a swatch's shape lie on the bounds `n` has once it is on the pixel grid.
    pub(crate) fn align(&self, d: &Document, n: &mut Node) {
        super::object::align_new_object(d, n);
        if (self.fill_shape.is_some() || self.stroke_shape.is_some()) && n.extras().pixel_aligned {
            super::object::snap_if_aligned(n);
            self.place_swatches(n);
        }
    }

    /// Lay the current fill and stroke of this look that have a swatch's shape on the bounds of `n`.
    fn place_swatches(&self, n: &mut Node) {
        for (fill, shape) in [(true, self.fill_shape), (false, self.stroke_shape)] {
            // A caller can have given the look another paint since.
            let shaped = |p: &&Paint| matches!(p, Paint::Gradient(g) if g.geom.is_some() && g.geom == shape);
            if let Some(paint) = self.appearance.paint_at(None, fill).filter(shaped) {
                let bounds = item_paint_bounds(n, None, fill);
                n.appearance.set_paint_at(None, fill, new_art_paint_on(paint, bounds));
            }
        }
    }

    /// Does this look place gradients on the bounds of the object it is given to?
    pub(crate) fn places_gradients(&self) -> bool {
        self.unit_box && self.appearance.has_placed_gradient()
    }
}

impl Session {
    /// Leave new art no paint of a pattern that the document in front lacks, after Undo, a switch to
    /// another document or a selection may have left it one ([`PaintDefaults::settle_patterns`]).
    /// `redone`: Redo or the restoration of a live preview just brought the document back. The
    /// untouched default fill and stroke also take the color mode of a document that just came to
    /// the front.
    pub(crate) fn settle_new_art_patterns(&mut self, redone: bool) {
        if let Some(st) = self.active.and_then(|i| self.docs.get(i)) {
            self.paint.settle_patterns(&st.doc, st.uid, redone);
        }
    }

    /// With nothing selected, the existing container a newly created path would draw inside.
    /// Draw Inside reuses a clip group or creates a plain group at the target's position,
    /// inheriting its parent's drawing.
    pub fn new_art_parent(&self) -> Option<vectorcraft_doc::NodeId> {
        let st = self.active()?;
        if self.draw_mode == crate::DrawMode::Inside
            && let Some(target) = self.draw_inside.filter(|id| st.doc.node(*id).is_some())
        {
            return st.doc.parent_of(target);
        }
        st.insertion_parent_for_path()
    }

    /// The template as new art takes it now ([`PaintDefaults::template`]).
    fn template(&self) -> Option<&Appearance> {
        self.paint.template(self.prefs.new_art_basic)
    }

    /// Does New Art Has Basic Appearance keep an inherited template from new art?
    fn basic_only(&self) -> bool {
        self.paint.inherited && self.prefs.new_art_basic
    }

    /// The look of new art painted with `fill` and `stroke` (weight `width`) on its top fill and
    /// stroke: the template's, else one plain fill and stroke. The current fill and stroke have the
    /// shape their swatches give them.
    pub(crate) fn new_art_look(&self, fill: Paint, stroke: Paint, width: f64) -> NewArt {
        let (fill, fill_shape) = swatch_shape(&self.paint, true, fill);
        let (stroke, stroke_shape) = swatch_shape(&self.paint, false, stroke);
        let Some(t) = self.template() else {
            return NewArt { fill_shape, stroke_shape, ..NewArt::plain(Appearance::basic(fill, stroke, width)) };
        };
        let mut appearance = t.clone();
        repaint(&mut appearance, true, fill);
        repaint(&mut appearance, false, stroke);
        if let Some(st) = appearance.stroke_mut() {
            st.width = width;
        }
        let (opacity, blend, style) = self.new_art_transparency();
        NewArt {
            appearance,
            opacity,
            blend,
            style: style.map(str::to_string),
            styled: self.new_art_styled(),
            unit_box: true,
            fill_shape,
            stroke_shape,
        }
    }

    /// What keeps the current gradients fitted to path `id` (to its compound path when it is a member
    /// of one) while a tool draws on from it: the ones it has as an object with its bounds takes
    /// them.
    pub(crate) fn swatch_fit(&self, id: NodeId) -> SwatchFit {
        let mut fit = SwatchFit { id, fill: None, stroke: None };
        let Some(st) = self.active() else { return fit };
        fit.id = super::path::compound_or_self(&st.doc, id);
        // The matching objects of a Global Edit keep their own paints.
        if super::globaledit::shares_paints(st, fit.id, true) {
            return fit;
        }
        let Some(n) = st.doc.node(fit.id) else { return fit };
        let shown = |fill: bool| {
            let gradient = matches!(self.paint.swatch_place(fill), Some(SwatchPlace::Gradient { .. }));
            (gradient && self.has_swatch_of(n, None, fill, fill, false)).then(|| self.paint.shown(fill))
        };
        (fit.fill, fit.stroke) = (shown(true), shown(false));
        fit
    }

    /// Whether `n` shows the current fill (`fill`) or stroke swatch on `item`.
    pub(crate) fn has_current_swatch(&self, n: &Node, item: Option<usize>, fill: bool) -> bool {
        self.has_swatch_of(n, item, fill, fill, true)
    }

    /// [`Session::has_current_swatch`] for the current fill (`from`) or stroke, which can be on the
    /// other row: the Blob Brush fills its art with the current stroke.
    fn has_swatch_of(&self, n: &Node, item: Option<usize>, fill: bool, from: bool, allow_other_bounds: bool) -> bool {
        let paint = super::paint::proxy_paint(n, !fill, item);
        match self.paint.swatch_place(from) {
            None => false,
            Some(SwatchPlace::Pattern) => {
                let shown = self.paint.shown(from);
                from == fill && matches!((paint, shown), (Paint::Pattern { pattern: a, .. }, Paint::Pattern { pattern: b, .. }) if a == b)
            }
            Some(SwatchPlace::Gradient { .. }) => {
                let swatch = self.paint.shown(from);
                let fits = |bounds| lies_as(&paint, &new_art_paint_on(&swatch, bounds));
                if matches!(n.kind, NodeKind::Text(_)) && n.appearance.item_of_kind(item, fill).is_none() && (!fill || n.extras().colorize.is_none())
                {
                    // The characters' paints lie in text space.
                    let fits_box = |stroke: bool, item| n.proxy_paint(stroke, item).is_some_and(|(_, _, bounds)| fits(Some(bounds)));
                    return fits_box(!fill, item) || (allow_other_bounds && fits_box(fill, None));
                }
                fits(item_paint_bounds(n, item, fill)) || (allow_other_bounds && item_paint_bounds(n, None, !fill).is_some_and(|b| fits(Some(b))))
            }
        }
    }

    /// The current fill or stroke that `n` has on item `item` as its fill (`fill`) or stroke, as
    /// that swatch lies there, and how it lies.
    fn swatch_shown_by(&self, n: &Node, item: Option<usize>, fill: bool) -> Option<(&Paint, SwatchPlace)> {
        let from = [fill, !fill].into_iter().find(|from| self.has_swatch_of(n, item, fill, *from, true))?;
        let paint = if from { &self.paint.fill } else { &self.paint.stroke };
        self.paint.swatch_place(from).map(|place| (paint, place))
    }

    /// The look of new type (`text.create`): the template's fills, strokes and effects when it is
    /// more than one plain fill and stroke or comes from a graphic style (of this document or
    /// another), else none of its own, so the characters' fill and stroke show. The document's own
    /// default look (its redefined Default Graphic Style, which [`reset`] gives new art) leaves type
    /// plain as the shipped default does; the same look taken from the selection does not. The
    /// template is not repainted with the fill and stroke proxies.
    pub(crate) fn new_type_look(&self) -> NewArt {
        let plain = || NewArt::plain(Appearance::default());
        let Some(t) = self.template() else { return plain() };
        let styled = self.new_art_styled();
        let default_look =
            || !self.paint.inherited && self.active().and_then(|st| redefined_default_style(&st.doc)).is_some_and(|g| style_look(g).approx_eq(t));
        if !styled && (t.is_basic() || default_look()) {
            return plain();
        }
        let (opacity, blend, style) = self.new_art_transparency();
        NewArt { opacity, blend, style: style.map(str::to_string), styled, unit_box: true, ..NewArt::plain(t.clone()) }
    }

    /// Does the next object drawn take its look from a graphic style, in this document or the one
    /// the style was taken from?
    fn new_art_styled(&self) -> bool {
        !self.basic_only() && self.paint.style.is_some()
    }

    /// The appearance of the next object drawn (the Appearance panel shows it with nothing
    /// selected). Placed gradients are relative to the unit box.
    pub fn new_art(&self) -> Appearance {
        self.new_art_look(self.paint.fill.clone(), self.paint.stroke.clone(), self.paint.stroke_width).appearance
    }

    /// The opacity, blend mode and graphic style (name) of the next object drawn. The style is
    /// left out in a document other than the one it was taken from, so new art there is not
    /// linked to a style of the same name.
    pub fn new_art_transparency(&self) -> (f32, BlendMode, Option<&str>) {
        if self.basic_only() {
            return (1.0, BlendMode::Normal, None);
        }
        let here = self.active().map(|st| st.uid);
        let style = self.paint.style.as_deref().filter(|_| self.paint.style_doc.is_some() && self.paint.style_doc == here);
        (self.paint.opacity, self.paint.blend, style)
    }

    /// The stroke of the next object drawn (the Stroke panel shows it with nothing selected).
    pub fn new_art_stroke(&self) -> StrokeLayer {
        let template = self.template().and_then(Appearance::stroke);
        let mut st = template.cloned().unwrap_or_else(|| StrokeLayer::new(Paint::None, 0.0));
        (st.paint, st.width) = (self.paint.stroke.clone(), self.paint.stroke_width);
        st
    }

    /// The template for an edit (`stroke.set`), with a stroke to edit. One inherited from a selection
    /// stays inherited, so New Art Has Basic Appearance still keeps all of it from new art; while the
    /// option is on, a plain template of new art's own replaces it.
    fn new_art_template_mut(&mut self) -> &mut Appearance {
        if self.basic_only() {
            let p = &mut self.paint;
            (p.appearance, p.opacity, p.blend, p.style, p.inherited) = (None, 1.0, BlendMode::Normal, None, false);
        }
        let t = self.paint.appearance.get_or_insert_with(|| Appearance::basic(Paint::None, Paint::None, 0.0));
        if t.stroke().is_none() {
            t.set_stroke(Paint::None);
        }
        t
    }

    /// `edit` the template's top stroke (see [`Session::new_art_template_mut`], which always gives it
    /// one). An inherited template that New Art Has Basic Appearance keeps from new art stays for when
    /// the option goes off, unless the edit changes more than the weight, which the proxies hold.
    pub(crate) fn edit_new_art_stroke(&mut self, edit: impl FnOnce(&mut StrokeLayer)) {
        if !self.basic_only() {
            if let Some(st) = self.new_art_template_mut().stroke_mut() {
                edit(st);
            }
            return;
        }
        let plain = self.new_art_stroke();
        let mut edited = plain.clone();
        edit(&mut edited);
        edited.width = plain.width;
        if edited != plain
            && let Some(st) = self.new_art_template_mut().stroke_mut()
        {
            *st = edited;
        }
    }

    /// A graphic style clicked with nothing selected: new art takes it (`add`: its fills, strokes
    /// and effects on top of the look new art has, unlinked). The fill and stroke proxies show the
    /// topmost fill and stroke that leaves.
    pub(crate) fn new_art_style(&mut self, g: &GraphicStyle, add: bool) {
        let ap = style_look(g);
        if ap.stroke().is_some() {
            self.forget_weight_steps();
        }
        if add {
            let mut stacked = self.new_art();
            stacked.items.extend(ap.items);
            stacked.effects.extend(ap.effects);
            let kept_place = |fill| {
                self.paint.swatch_place(fill).filter(|_| stacked.paint_at(None, fill).is_some_and(|paint| lies_as(paint, &self.paint.shown(fill))))
            };
            let places = SwatchPlaces { fill: kept_place(true), stroke: kept_place(false) };
            let (opacity, blend, _) = self.new_art_transparency();
            self.paint.patterns.look_taken(true, true);
            self.take_new_art(stacked, opacity, blend, None, false);
            self.paint.places = places;
            return;
        }
        self.paint.patterns.all_chosen();
        self.take_new_art(ap, g.opacity, g.blend, Some(g.name.clone()), false);
    }

    /// Make `ap` (placed gradients relative to the unit box) and this transparency the template,
    /// and its top fill, stroke and weight the proxies. `style` is a graphic style of the
    /// document in front.
    fn take_new_art(&mut self, ap: Appearance, opacity: f32, blend: BlendMode, style: Option<String>, inherited: bool) {
        let style_doc = style.as_ref().and_then(|_| self.active().map(|st| st.uid));
        let p = &mut self.paint;
        (p.fill, p.stroke) = (unplaced(&ap.fill_paint()), unplaced(&ap.stroke_paint()));
        p.places = SwatchPlaces::default();
        if let Some(st) = ap.stroke() {
            p.stroke_width = st.width;
        }
        (p.appearance, p.opacity, p.blend, p.style, p.style_doc, p.inherited) = (Some(ap), opacity, blend, style, style_doc, inherited);
    }

    /// After each command: with New Art Has Basic Appearance off, new art takes the appearance of
    /// the first selected object (so the last selection's once nothing is selected). Not while the
    /// Live Paint Bucket is the active tool: the fill and stroke are the colors it paints with. Nor
    /// after a command that changed only them (`defaultsOnly`) or edited selected characters,
    /// unless a later step of a batch changed what new art would take
    /// ([`Session::new_art_source`]). While the Shape Builder is active, the fill it paints with
    /// stays ([`Session::tool_paints`]). A weight that Undo gave back
    /// ([`Session::give_weight_back`]) stays beside the rest of the look Undo restored.
    pub(crate) fn inherit_new_art(&mut self) {
        let (fill, stroke) = (self.tool_paints(false), self.tool_paints(true));
        if self.prefs.new_art_basic || (fill && stroke) {
            return;
        }
        let Some(source) = self.new_art_source() else { return };
        if matches!(&self.defaults_only_ran, Some(Some(ran)) if *ran == source) {
            return;
        }
        // A selected dot (a Paintbrush click's) does not give new art its look: its stroke drops
        // the dashes, profile and arrowheads that a zero-length segment cannot paint.
        if self.active().and_then(|st| st.doc.node(source.id)).is_some_and(is_dot) {
            return;
        }
        if let Some(stash) = &mut self.batch_stash {
            stash.chosen = None;
        }
        let before = self.paint.clone();
        let places = self.places_kept_by(source.id, [fill, stroke]);
        let given_back =
            self.weight_given_back.as_ref().filter(|(weight, from)| *weight == before.stroke_width && *from == source).map(|(weight, _)| *weight);
        let NewArtSource { appearance, opacity, blend, style, .. } = source;
        let kept_fill = fill.then(|| self.paint.fill.clone());
        let kept_stroke = stroke.then(|| (self.paint.stroke.clone(), self.paint.stroke_width));
        self.paint.patterns.look_taken(!fill, !stroke);
        self.take_new_art(appearance, opacity, blend, style, true);
        let p = &mut self.paint;
        // New art whose kept paint differs from the selection's is not linked to its graphic style.
        if kept_fill.as_ref().is_some_and(|f| *f != p.fill) || kept_stroke.as_ref().is_some_and(|(s, w)| *s != p.stroke || *w != p.stroke_width) {
            p.style = None;
        }
        if let Some(f) = kept_fill {
            p.fill = f;
        }
        if let Some((s, w)) = kept_stroke {
            (p.stroke, p.stroke_width) = (s, w);
        }
        p.places = places;
        // Nor is new art with a weight of its own.
        if let Some(w) = given_back.filter(|w| *w != p.stroke_width) {
            p.stroke_width = w;
            p.style = None;
        }
        // Inheriting the same look after another command does not count as a fresh choice.
        if *p != before {
            p.patterns.look_chosen(!fill, !stroke);
        }
        // A preview from a selection that gives new art no look (nothing, or a dot) keeps the
        // paints from before it, which a cancel puts back.
        if self.previewing
            && self
                .active()
                .and_then(|st| st.interaction.as_ref())
                .is_some_and(|it| it.inherited_preview_paint.is_none() && gives_no_look(&it.doc, &it.selection))
            && let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut())
        {
            it.inherited_preview_paint = Some(before);
        }
        self.settle_new_art_patterns(false);
    }

    /// How the fill and stroke that new art takes from object `id` lie on art: as the swatches they
    /// were chosen as while the object has them so, or while the active tool keeps the fill or
    /// stroke it paints with (`painted`).
    fn places_kept_by(&self, id: NodeId, painted: [bool; 2]) -> SwatchPlaces {
        let object = self.active().and_then(|st| st.doc.node(id)).map(super::style::capture_source);
        let kept = |fill: bool, painted: bool| {
            if painted { self.paint.swatch_place(fill) } else { self.swatch_shown_by(object?, None, fill).map(|(_, place)| place) }
        };
        SwatchPlaces { fill: kept(true, painted[0]), stroke: kept(false, painted[1]) }
    }

    /// Undo of a weight step gives new art its earlier weight back: `after` becomes `before`, unless another weight was
    /// chosen since.
    pub(crate) fn give_weight_back(&mut self, before: f64, after: f64) {
        if crate::history::turn_new_art_weight(&mut self.paint, after, before) && !self.prefs.new_art_basic {
            self.weight_given_back = self.new_art_source().map(|source| (before, source));
        }
    }

    /// Gives new art the stroke weight `width` chosen for it ([`Session::forget_weight_steps`]).
    pub(crate) fn choose_new_art_weight(&mut self, width: f64) {
        self.paint.stroke_width = width;
        self.forget_weight_steps();
    }

    /// A weight chosen for new art stands over the one that weight steps made earlier in the interaction in progress
    /// give it.
    fn forget_weight_steps(&mut self) {
        if let Some(step) = self.weight_steps_mut() {
            *step = None;
        }
    }

    /// The weight steps of the interaction in progress ([`crate::Interaction::new_art_weight`]), also while a command
    /// from outside it runs.
    pub(crate) fn weight_steps_mut(&mut self) -> Option<&mut Option<(f64, f64)>> {
        let it = if self.in_interaction() { self.active_mut()?.interaction.as_mut()? } else { &mut self.held_interaction.as_mut()?.interaction };
        Some(&mut it.new_art_weight)
    }

    /// What [`Session::inherit_new_art`] gives new art: the appearance of the active document's
    /// first selected object, if any (for a member of a compound path or compound shape, the
    /// compound's, which draws it).
    pub(crate) fn new_art_source(&self) -> Option<NewArtSource> {
        let st = self.active()?;
        let n = super::appearance_owner(&st.doc, st.doc.node(*st.selection.subjects().first()?)?);
        Some(NewArtSource {
            doc: st.uid,
            id: n.id,
            appearance: super::style::captured(n),
            opacity: n.opacity,
            blend: n.blend,
            style: super::style::linked_style(&st.doc, n).map(|g| g.name.clone()),
        })
    }

    /// After a command changed the selection, with New Art Has Basic Appearance on: the fill and
    /// stroke proxies and the weight take what the selection shows in them, so new art looks like
    /// it. A paint the selected objects don't share (a "?" proxy) stays as it was, and art without
    /// paint (a placed image that isn't colorized, whose None would make new art invisible) changes
    /// nothing. The template is left alone, and without a stroke to show the weight stays too.
    /// Untouched default paints that the selection shows too are not a choice of those colors.
    /// With the option off, a selection that gives new art its look counts as choosing that look again.
    pub(crate) fn load_selection_paints(&mut self) {
        if !self.prefs.new_art_basic {
            let (fill, stroke) = (self.tool_paints(false), self.tool_paints(true));
            if !(fill && stroke) && self.active().is_some_and(|st| !gives_no_look(&st.doc, &st.selection)) {
                self.paint.patterns.look_chosen(!fill, !stroke);
            }
            return;
        }
        // A Live Paint group with edges and no faces shows only a stroke.
        let has_paint = [false, true].into_iter().any(|stroke| {
            self.proxy_source(stroke)
                .is_some_and(|(n, _)| matches!(n.kind, NodeKind::Text(_)) || !n.appearance.items.is_empty() || n.extras().colorize.is_some())
        });
        if !has_paint {
            return;
        }
        let read = self.read_selection_paints();
        let (fill_mixed, stroke_mixed) = self.proxy_mixed_with_tally(read.as_ref());
        let (fill, stroke) = self.proxy_paints();
        let weight_mixed = read.as_ref().map_or_else(|| self.active().is_some_and(crate::DocState::proxy_weight_mixed), |p| p.weight_mixed());
        let weight = self.proxy_stroke().filter(|st| st.paint != Paint::None && !weight_mixed).map(|st| st.width);
        // A proxy that shows the color the active tool paints with (the Shape Builder's fill) keeps it.
        // Both are matched with the current paints before either replaces one: the selection can have the two swapped.
        let fill = (!fill_mixed && !self.tool_paints(false)).then(|| self.selected_choice(true, &fill));
        let stroke = (!stroke_mixed && !self.tool_paints(true)).then(|| self.selected_choice(false, &stroke));
        for (fill, choice) in [(true, fill), (false, stroke)] {
            if let Some(choice) = choice {
                self.choose_selected(fill, choice);
            }
        }
        if let Some(width) = weight.filter(|_| !self.tool_paints(true)) {
            self.choose_new_art_weight(width);
        }
        self.settle_new_art_patterns(false);
    }

    /// What `paint`, which the selection shows as its fill (`fill`) or stroke, is for new art. A
    /// current paint stays a swatch while the selected object has it as that swatch lies there, as
    /// an object just drawn does.
    fn selected_choice(&self, fill: bool, paint: &Paint) -> SelectedChoice {
        let Some((n, item)) = self.proxy_source(!fill) else {
            return SelectedChoice::Shown(unplaced(paint), self.paint.swatch_place(fill));
        };
        match self.swatch_shown_by(&n, item, fill) {
            Some((_, SwatchPlace::Pattern)) => SelectedChoice::Swatch(paint.clone(), SwatchPlace::Pattern),
            Some((current, place)) => SelectedChoice::Swatch(current.clone(), place),
            None => SelectedChoice::Shown(unplaced(paint), None),
        }
    }

    /// Choose `choice` ([`Session::selected_choice`]) as the fill (`fill`) or stroke for new art.
    fn choose_selected(&mut self, fill: bool, choice: SelectedChoice) {
        match choice {
            SelectedChoice::Swatch(paint, place) => self.paint.choose_placed(fill, paint, Some(place)),
            SelectedChoice::Shown(paint, place) => {
                self.paint.choose_shown(fill, paint);
                *self.paint.places.slot_mut(fill) = place;
            }
        }
    }

    /// The [`SelectionPaints`] of a whole-object selection ([`objects_only`]), read now and kept
    /// in its [`SelectionRecord`] when the record holds none. A character range can override
    /// either paint comparison while the tally still supplies the weight comparison.
    /// Returns `None` with an active Appearance item that the proxies show ([`Session::proxy_item`]),
    /// a selected object in a Live Paint group, or picked gradient mesh points.
    fn read_selection_paints(&mut self) -> Option<SelectionPaints> {
        if self.proxy_item().is_some() {
            return None;
        }
        let st = self.active_mut()?;
        if !objects_only(&st.selection) {
            return None;
        }
        if st.selection_paints().is_none() {
            let paints = SelectionPaints::of(&st.doc, &st.selection.objects);
            let settled = st.selection_record().and_then(|r| r.settled);
            st.selection_record =
                Some(SelectionRecord { doc: Arc::downgrade(&st.doc), objects: st.selection.objects.clone(), settled, paints: Some(paints) });
        }
        let paints = st.selection_paints()?.clone();
        (!paints.in_live_paint() && self.fill_mesh_points().is_empty()).then_some(paints)
    }
}

fn set_basic(s: &mut Session, p: &Value) -> Result<Value> {
    let on = switch_or(p, "on", !s.prefs.new_art_basic, "appearance.setNewArtBasic")?;
    s.prefs.new_art_basic = on;
    Ok(json!({ "on": on }))
}

fn describe(s: &mut Session, _: &Value) -> Result<Value> {
    let (opacity, blend, _) = s.new_art_transparency();
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let style = s.doc().ok().and_then(|st| look.linked_style(&st.doc)).and_then(|i| s.doc().ok()?.doc.graphic_styles.get(i)).map(|g| g.name.clone());
    Ok(json!({
        "basic": s.prefs.new_art_basic,
        "appearance": s.new_art(),
        "opacity": (opacity * 100.0).round(),
        "blend": blend.label(),
        "graphicStyle": style,
        "inherited": s.paint.inherited && !s.basic_only(),
    }))
}

/// The defaults for new art reset (`paint.default`, `file.new`, `file.newFromTemplate` and Use
/// Profile Defaults): white fill and 1 pt black stroke in the document's color mode, no template,
/// full opacity; in a document whose Default Graphic Style was redefined, that style's fills,
/// strokes and effects at full opacity, not linked to the style. The shipped white and black then
/// follow the color mode of the document in front until another paint is chosen.
pub(crate) fn reset(s: &mut Session) {
    let mode = s.active().map_or(ColorMode::Rgb, |st| st.doc.color_mode);
    s.paint.reset(mode);
    s.forget_weight_steps();
    let style = s.doc().ok().and_then(|st| redefined_default_style(&st.doc)).cloned();
    if let Some(g) = style {
        s.paint.patterns.look_taken(true, true);
        s.take_new_art(style_look(&g), 1.0, BlendMode::Normal, None, false);
    }
}

/// `d`'s Default Graphic Style when its fills, strokes, effects or transparency differ from the
/// shipped style's (white fill, 1 pt black stroke), the shipped colors converted to `d`'s color mode
/// as a New Document profile's are: through `d`'s own color settings, or through the working spaces,
/// which convert them in a document that is assigned its profile afterward.
pub(crate) fn redefined_default_style(d: &Document) -> Option<&GraphicStyle> {
    let g = d.graphic_styles.iter().find(|g| g.name == DEFAULT_GRAPHIC_STYLE)?;
    let same =
        |o: &GraphicStyle| (&o.appearance, o.opacity, o.blend, o.isolate, o.knockout) == (&g.appearance, g.opacity, g.blend, g.isolate, g.knockout);
    if [ColorMode::Rgb, ColorMode::Cmyk]
        .into_iter()
        .any(|mode| same(&GraphicStyle::new(DEFAULT_GRAPHIC_STYLE, Appearance::default_art_for_mode(mode))))
    {
        return None;
    }
    let shipped_through = |through: Arc<cms::Cms>| {
        let mut shipped = Document::new_with_mode(1.0, 1.0, ColorMode::Rgb);
        shipped.graphic_styles.retain(|o| o.name == DEFAULT_GRAPHIC_STYLE);
        cms::with_active(through, || {
            super::colormgmt::set_color_mode(&mut shipped, d.color_mode, true, None, super::colormgmt::Grays::Profile);
        });
        shipped.graphic_styles.first().is_some_and(same)
    };
    if d.color_mode != ColorMode::Rgb && (shipped_through(super::colormgmt::doc_cms(d)) || shipped_through(cms::working())) {
        return None;
    }
    Some(g)
}
