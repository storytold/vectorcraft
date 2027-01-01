//! The appearance model: a stack of fills and strokes, each with its own opacity, blend mode and
//! effects, plus object-level effects.

use serde::{Deserialize, Serialize};
use vectorcraft_color::{BlendMode, Color, ContourGradient, Paint};

mod layers;
mod mesh_inks;
mod profile;
mod stroke_style;
mod wire;

pub(crate) use layers::read_miter_limit;
pub use layers::{
    Effect, FillLayer, ON_ART, StrokeGradientMode, StrokeLayer, miter_limit_in_range, normalize_profile_start, stroke_paint_bounds,
    stroke_width_in_range, takes_on_art,
};
pub use mesh_inks::{
    CutMesh, MeshCorner, MeshInks, MeshSource, existing_mesh_ink_losses, note_recolored_meshes, recolor_with_mesh_sources, with_mesh_inks,
    with_mesh_sources,
};
pub(crate) use mesh_inks::{Cutting, kept_corners, kept_links};
pub use profile::{AngleProfile, PressureProfile, ProfilePreset, SavedProfile, StepClusters, WidthProfile};
pub use stroke_style::{ArrowAlign, Arrowhead, CustomArrowhead, Dash, LineCap, LineJoin, StrokeAlign};

/// The Rasterize effect ID.
pub const RASTERIZE: &str = "rasterize";

/// The renderer draws at most this many Rasterize effects in a stack, counting from the end.
pub const MAX_RASTERIZE: usize = 16;

/// Source inks of a transient generated paint, retained only for export diagnostics.
pub type PaintSources = Option<std::sync::Arc<Vec<(Color, Option<String>)>>>;

/// One entry of the appearance stack.
// Stroke layers are larger than fills; an appearance holds a few of each.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AppearanceItem {
    Fill(FillLayer),
    Stroke(StrokeLayer),
}

impl AppearanceItem {
    pub fn is_fill(&self) -> bool {
        matches!(self, AppearanceItem::Fill(_))
    }
    /// `"fill"` or `"stroke"` (the serialized `kind`).
    pub fn kind_name(&self) -> &'static str {
        if self.is_fill() { "fill" } else { "stroke" }
    }
    pub fn paint(&self) -> &Paint {
        match self {
            AppearanceItem::Fill(f) => &f.paint,
            AppearanceItem::Stroke(s) => &s.paint,
        }
    }
    pub fn paint_mut(&mut self) -> &mut Paint {
        match self {
            AppearanceItem::Fill(f) => &mut f.paint,
            AppearanceItem::Stroke(s) => &mut s.paint,
        }
    }
    pub fn visible(&self) -> bool {
        match self {
            AppearanceItem::Fill(f) => f.visible,
            AppearanceItem::Stroke(s) => s.visible,
        }
    }
    /// Is this a hidden fill or stroke that is there for Crop Marks to go around
    /// ([`FillLayer::measure_for_marks`], [`StrokeLayer::measure_for_marks`])?
    pub fn measure_for_marks(&self) -> bool {
        match self {
            AppearanceItem::Fill(f) => f.measure_for_marks,
            AppearanceItem::Stroke(s) => s.measure_for_marks,
        }
    }
    pub fn opacity(&self) -> f32 {
        match self {
            AppearanceItem::Fill(f) => f.opacity,
            AppearanceItem::Stroke(s) => s.opacity,
        }
    }
    pub fn blend(&self) -> BlendMode {
        match self {
            AppearanceItem::Fill(f) => f.blend,
            AppearanceItem::Stroke(s) => s.blend,
        }
    }
    /// Whether [`Self::blend`] is Darken in place of Normal because the item overprints
    /// ([`FillLayer::darkened`]).
    pub fn darkened(&self) -> bool {
        match self {
            AppearanceItem::Fill(f) => f.darkened,
            AppearanceItem::Stroke(s) => s.darkened,
        }
    }
    /// The blend mode the document gives the item: Normal for a [`Self::darkened`] one. Art made
    /// from the item's paint that does not overprint, such as the faces of a 3D effect, takes it.
    pub fn knockout_blend(&self) -> BlendMode {
        if self.darkened() { BlendMode::Normal } else { self.blend() }
    }
    /// The item's own live effects (applied to this fill or stroke only).
    pub fn effects(&self) -> &Vec<Effect> {
        match self {
            AppearanceItem::Fill(f) => &f.effects,
            AppearanceItem::Stroke(s) => &s.effects,
        }
    }
    pub fn effects_mut(&mut self) -> &mut Vec<Effect> {
        match self {
            AppearanceItem::Fill(f) => &mut f.effects,
            AppearanceItem::Stroke(s) => &mut s.effects,
        }
    }
    /// Whether this visible fill or stroke with a paint has effects of its own that can create pixels
    /// without painted input ([`Effect::paints_without_input`]). A fill or a stroke with weight
    /// provides an area for clipping ([`effects_paint_without_input`]). An SVG filter must have a
    /// primitive that can create pixels. This check treats Transform Objects on as placing the image.
    /// The effect evaluator validates the filter XML and checks the actual movement and copies.
    pub fn paints_without_input(&self) -> bool {
        let weightless = matches!(self, AppearanceItem::Stroke(s) if s.width <= 0.0);
        if !self.visible() || self.paint().is_none() {
            return false;
        }
        let places = self.can_place_image();
        effects_paint_without_input(self.effects(), !weightless, may_create_pixels, |e| places && moves_objects(e))
    }
    /// Whether a Transform effect of this fill or stroke can place the image of a Rasterize effect
    /// before it. It cannot on a stroke with a visible Feather, Inner Glow or Rasterize with Create
    /// Clipping Mask, which cut to the outline of what the stroke paints.
    pub fn can_place_image(&self) -> bool {
        let cuts = |e: &Effect| e.clips_to_outline() || (e.visible && matches!(e.id.as_str(), "stylize.feather" | "stylize.innerGlow"));
        self.is_fill() || !self.effects().iter().any(cuts)
    }
    /// Whether this fill or stroke overprints.
    pub fn overprint(&self) -> bool {
        match self {
            AppearanceItem::Fill(f) => f.overprint,
            AppearanceItem::Stroke(s) => s.overprint,
        }
    }
    pub fn overprint_mut(&mut self) -> &mut bool {
        match self {
            AppearanceItem::Fill(f) => &mut f.overprint,
            AppearanceItem::Stroke(s) => &mut s.overprint,
        }
    }
}

/// [`effects_paint_without_input`] as the document reads the effects, without evaluating them: an
/// SVG filter by its tags ([`may_create_pixels`]), and a Transform effect with Transform Objects on
/// as one that places the image.
pub(crate) fn effects_leave_pixels(effects: &[Effect], area: bool) -> bool {
    effects_paint_without_input(effects, area, may_create_pixels, moves_objects)
}

/// Whether Transform effect `e` has Transform Objects on.
fn moves_objects(e: &Effect) -> bool {
    crate::random_transform::flag(&e.params, "objects", true)
}

/// The elements of an SVG filter that only work on what they read: clear input stays clear.
pub const INPUT_PRIMITIVES: &[&str] =
    &["feBlend", "feDisplacementMap", "feDropShadow", "feGaussianBlur", "feMerge", "feMergeNode", "feMorphology", "feOffset", "feTile"];

/// Whether `effect`, when it is an SVG filter, has a filter tag and a primitive that can create pixels
/// without painted input: any but [`INPUT_PRIMITIVES`]. The tags are scanned, and the XML is not
/// validated.
fn may_create_pixels(effect: &Effect) -> bool {
    if effect.id != Appearance::SVG_FILTER {
        return true;
    }
    let Some(xml) = effect.params.get("xml").and_then(serde_json::Value::as_str).filter(|xml| crate::SvgFilter::is_short_enough(xml)) else {
        return false;
    };
    let tags = || {
        let names = xml.split('<').skip(1).filter_map(|tag| tag.split(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>')).next());
        names.filter(|name| !name.starts_with(['!', '?'])).map(|name| name.split_once(':').map_or(name, |(_, local)| local))
    };
    tags().any(|tag| tag == "filter") && tags().any(|tag| tag.starts_with("fe") && !INPUT_PRIMITIVES.contains(&tag))
}

/// Whether the visible ones of `effects`, applied in their order to art without pixels, leave pixels
/// ([`Effect::paints_without_input`]). `area` says whether the outline of the art has an area, as
/// that of a stroke of no weight has not: a Rasterize with Create Clipping Mask clips to that
/// outline, which leaves nothing where it has no area, unless an earlier Rasterize on white drew an
/// image for it to clip to. Each stage counts only its last [`MAX_RASTERIZE`] visible Rasterize
/// effects. A visible Transform effect that `places` accepts places the image of the effects before
/// it and starts a new stage. If any Rasterize clips art without an area, all effects share one
/// stage. An effect that paints without input and that `reads` refuses draws nothing.
pub fn effects_paint_without_input(effects: &[Effect], area: bool, reads: impl Fn(&Effect) -> bool, places: impl Fn(&Effect) -> bool) -> bool {
    let can_place = area || !effects.iter().any(Effect::clips_to_outline);
    let (mut drawn, mut image) = (false, area);
    for stage in effects.split(|e| can_place && e.visible && e.id == "distort.transform" && places(e)) {
        let visible = stage.iter().filter(|e| e.visible);
        let mut left_out = visible.clone().filter(|e| e.id == "rasterize").count().saturating_sub(MAX_RASTERIZE);
        for e in visible {
            if e.id == "rasterize" && left_out > 0 {
                left_out -= 1;
                continue;
            }
            if e.clips_to_outline() && !image {
                drawn = false;
            } else if e.paints_without_input() && reads(e) {
                drawn = true;
                image |= e.id == "rasterize";
            }
        }
    }
    drawn
}

/// Appearance attributes. `items` is in paint order: `items[0]` is painted first (the bottom of the
/// Appearance panel list).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub items: Vec<AppearanceItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Groups, layers, type and images: how many items paint below the object's contents (its
    /// members, type's characters, or an image's pixels), the slot of the Appearance panel's
    /// Contents (Characters) row. `None`: every item paints above the contents (see
    /// [`Self::contents_at`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents_index: Option<usize>,
}

/// Give `g` the exact vector and freeform points of `o` where each is within rounding (1e-6 pt) of
/// them. A radial, conic or diamond gradient's extent across its vector (the vector's length times
/// the aspect) has to be that near too. Aspects of opposite signs, which turn a conic gradient
/// opposite ways, are never that near.
pub(crate) fn snap_gradient(g: &mut vectorcraft_color::GradientPaint, o: &vectorcraft_color::GradientPaint) {
    use vectorcraft_color::GradientKind::{Conic, Diamond, Radial};
    let has_extent = matches!(g.gradient.kind, Radial | Conic | Diamond);
    let across = |geom: &vectorcraft_color::GradientGeom| (geom.end - geom.start) * geom.aspect;
    if let (Some(ga), Some(go)) = (&mut g.geom, &o.geom)
        && ga.start.distance(go.start) <= 1e-6
        && ga.end.distance(go.end) <= 1e-6
        && (ga.aspect - go.aspect).abs() <= 1e-6
        && (!has_extent || (across(ga) - across(go)).hypot() <= 1e-6)
        && ga.aspect.is_sign_negative() == go.aspect.is_sign_negative()
        && ga.focal_point().distance(go.focal_point()) <= 1e-6
    {
        *ga = *go;
    }
    if let (Some(fa), Some(fo)) = (&mut g.freeform, &o.freeform)
        && fa.points.len() == fo.points.len()
        && fa.points.iter().zip(&fo.points).all(|(p, q)| p.at.distance(q.at) <= 1e-6)
    {
        fa.points.iter_mut().zip(&fo.points).for_each(|(p, q)| p.at = q.at);
    }
}

impl Appearance {
    /// Illustrator's "basic appearance": one fill below one stroke.
    pub fn basic(fill: Paint, stroke: Paint, width: f64) -> Self {
        Self { items: vec![AppearanceItem::Fill(FillLayer::new(fill)), AppearanceItem::Stroke(StrokeLayer::new(stroke, width))], ..Self::default() }
    }
    /// White fill, 1 pt black stroke (the default for new art).
    pub fn default_art() -> Self {
        Self::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0)
    }

    /// The default fill and stroke in the document's color mode.
    pub fn default_art_for_mode(mode: crate::ColorMode) -> Self {
        if mode == crate::ColorMode::Cmyk {
            Self::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0)
        } else {
            Self::default_art()
        }
    }
    /// The topmost fill (what the Fill proxy shows).
    pub fn fill(&self) -> Option<&FillLayer> {
        self.items.iter().rev().find_map(|i| if let AppearanceItem::Fill(f) = i { Some(f) } else { None })
    }
    pub fn fill_mut(&mut self) -> Option<&mut FillLayer> {
        self.items.iter_mut().rev().find_map(|i| if let AppearanceItem::Fill(f) = i { Some(f) } else { None })
    }
    /// The topmost stroke (what the Stroke proxy shows).
    pub fn stroke(&self) -> Option<&StrokeLayer> {
        self.items.iter().rev().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
    }
    pub fn stroke_mut(&mut self) -> Option<&mut StrokeLayer> {
        self.items.iter_mut().rev().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
    }
    /// This appearance for other art: the pen pressure, tilt, bearing, rotation and wheel its
    /// strokes were drawn with, and the subpath their end arrowhead is on, stay with them.
    pub fn without_pressure(mut self) -> Self {
        for it in &mut self.items {
            if let AppearanceItem::Stroke(s) = it {
                s.end_arrow_subpath = None;
                s.pressure = None;
                s.tilt = None;
                s.bearing = None;
                s.rotation = None;
                s.wheel = None;
            }
        }
        self
    }
    pub fn fill_paint(&self) -> Paint {
        self.fill().map(|f| f.paint.clone()).unwrap_or(Paint::None)
    }
    /// Whether any visible fill has non-None paint. Unlike [`Self::fill`], this
    /// includes lower fills in the stack; zero opacity still counts for selecting its geometry.
    pub fn has_visible_fill(&self) -> bool {
        self.items.iter().any(|item| matches!(item, AppearanceItem::Fill(fill) if fill.visible && !fill.paint.is_none()))
    }
    pub fn stroke_paint(&self) -> Paint {
        self.stroke().map(|s| s.paint.clone()).unwrap_or(Paint::None)
    }
    /// Set the top fill's paint, creating a fill if there is none.
    pub fn set_fill(&mut self, p: Paint) {
        match self.fill_mut() {
            Some(f) => f.paint = p,
            None => self.insert_item(0, AppearanceItem::Fill(FillLayer::new(p))),
        }
    }
    /// Set the top stroke's paint, creating a 1 pt stroke if there is none.
    pub fn set_stroke(&mut self, p: Paint) {
        match self.stroke_mut() {
            Some(s) => s.paint = p,
            None => self.items.push(AppearanceItem::Stroke(StrokeLayer::new(p, 1.0))),
        }
    }
    pub fn stroke_width(&self) -> f64 {
        self.stroke().filter(|s| !s.paint.is_none()).map(|s| s.width).unwrap_or(0.0)
    }
    /// Is this a basic appearance: at most one fill and one stroke, none hidden or with its own
    /// opacity, blend mode or effects, and no object effects?
    pub fn is_basic(&self) -> bool {
        let count = |fill: bool| self.items.iter().filter(|i| i.is_fill() == fill).count();
        self.effects.is_empty()
            && self.contents_index.is_none()
            && count(true) <= 1
            && count(false) <= 1
            && self.items.iter().all(|i| i.visible() && i.effects().is_empty() && i.opacity() == 1.0 && i.blend() == BlendMode::Normal)
    }
    /// Fill item `index`, or the topmost fill for `None`. `None` when that item is not a fill.
    pub fn fill_at(&self, index: Option<usize>) -> Option<&FillLayer> {
        match index {
            None => self.fill(),
            Some(i) => match self.items.get(i)? {
                AppearanceItem::Fill(f) => Some(f),
                AppearanceItem::Stroke(_) => None,
            },
        }
    }
    pub fn fill_at_mut(&mut self, index: Option<usize>) -> Option<&mut FillLayer> {
        match index {
            None => self.fill_mut(),
            Some(i) => match self.items.get_mut(i)? {
                AppearanceItem::Fill(f) => Some(f),
                AppearanceItem::Stroke(_) => None,
            },
        }
    }
    /// Stroke item `index`, or the topmost stroke for `None`. `None` when that item is not a stroke.
    pub fn stroke_at(&self, index: Option<usize>) -> Option<&StrokeLayer> {
        match index {
            None => self.stroke(),
            Some(i) => match self.items.get(i)? {
                AppearanceItem::Stroke(s) => Some(s),
                AppearanceItem::Fill(_) => None,
            },
        }
    }
    pub fn stroke_at_mut(&mut self, index: Option<usize>) -> Option<&mut StrokeLayer> {
        match index {
            None => self.stroke_mut(),
            Some(i) => match self.items.get_mut(i)? {
                AppearanceItem::Stroke(s) => Some(s),
                AppearanceItem::Fill(_) => None,
            },
        }
    }
    /// `index` when it names a fill (`fill`) or stroke item, else `None` (the topmost one): the
    /// item a fill or stroke edit changes while item `index` is the Appearance panel's target.
    pub fn item_of_kind(&self, index: Option<usize>, fill: bool) -> Option<usize> {
        index.filter(|i| self.items.get(*i).is_some_and(|it| it.is_fill() == fill))
    }
    /// The fill the Fill proxy shows while item `index` is targeted: that item when it is a fill,
    /// else the topmost fill.
    pub fn fill_for(&self, index: Option<usize>) -> Option<&FillLayer> {
        self.fill_at(self.item_of_kind(index, true))
    }
    /// The stroke the Stroke proxy and panel show while item `index` is targeted.
    pub fn stroke_for(&self, index: Option<usize>) -> Option<&StrokeLayer> {
        self.stroke_at(self.item_of_kind(index, false))
    }
    /// Set the paint of fill item `index` (`None`: the top fill, created if missing). False when
    /// `index` is not a fill.
    pub fn set_fill_at(&mut self, index: Option<usize>, p: Paint) -> bool {
        if index.is_none() {
            self.set_fill(p);
            return true;
        }
        self.fill_at_mut(index).map(|f| f.paint = p).is_some()
    }
    /// Set the paint of stroke item `index` (`None`: the top stroke, created if missing). False
    /// when `index` is not a stroke.
    pub fn set_stroke_at(&mut self, index: Option<usize>, p: Paint) -> bool {
        if index.is_none() {
            self.set_stroke(p);
            return true;
        }
        self.stroke_at_mut(index).map(|s| s.paint = p).is_some()
    }
    /// The paint of fill (`fill`) or stroke item `index` (`None`: the topmost one).
    pub fn paint_at(&self, index: Option<usize>, fill: bool) -> Option<&Paint> {
        if fill { self.fill_at(index).map(|f| &f.paint) } else { self.stroke_at(index).map(|s| &s.paint) }
    }
    /// [`Self::set_fill_at`] or [`Self::set_stroke_at`].
    pub fn set_paint_at(&mut self, index: Option<usize>, fill: bool, p: Paint) -> bool {
        if fill { self.set_fill_at(index, p) } else { self.set_stroke_at(index, p) }
    }
    /// The effects of item `index`, or the object-level effects for `None`.
    pub fn effects_at(&self, index: Option<usize>) -> Option<&Vec<Effect>> {
        match index {
            None => Some(&self.effects),
            Some(i) => self.items.get(i).map(AppearanceItem::effects),
        }
    }
    /// Does `other` have the same object-level effects in the same order ([`Effect::same_row`])?
    pub fn same_effect_rows(&self, other: &Self) -> bool {
        self.effects.len() == other.effects.len() && self.effects.iter().zip(&other.effects).all(|(a, b)| a.same_row(b))
    }
    pub fn effects_mut(&mut self, index: Option<usize>) -> Option<&mut Vec<Effect>> {
        match index {
            None => Some(&mut self.effects),
            Some(i) => self.items.get_mut(i).map(AppearanceItem::effects_mut),
        }
    }
    /// The visible strokes that paint something.
    pub fn painted_strokes(&self) -> impl Iterator<Item = &StrokeLayer> {
        self.items.iter().filter_map(|i| match i {
            AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => Some(s),
            _ => None,
        })
    }
    /// The strokes that count in visual bounds: [`Self::painted_strokes`], and the hidden ones that
    /// Crop Marks go around ([`StrokeLayer::measure_for_marks`]).
    pub(crate) fn measured_strokes(&self) -> impl Iterator<Item = &StrokeLayer> {
        self.items.iter().filter_map(|i| match i {
            AppearanceItem::Stroke(s) if (s.visible || s.measure_for_marks) && !s.paint.is_none() => Some(s),
            _ => None,
        })
    }
    /// Does any fill draw: one that is shown, has paint and has an opacity above 0, wherever it
    /// sits in the stack?
    pub fn has_drawn_fill(&self) -> bool {
        self.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && f.opacity > 0.0))
    }
    /// Does any stroke draw: one that is shown, has paint, a weight above 0 and an opacity above
    /// 0, wherever it sits in the stack?
    pub fn has_drawn_stroke(&self) -> bool {
        self.painted_strokes().any(|s| s.width > 0.0 && s.opacity > 0.0)
    }
    /// Returns whether a container uses this appearance to paint its members' shapes: a fill
    /// ([`Self::has_drawn_fill`]) or a stroke ([`Self::has_drawn_stroke`]) draws, or the effects of
    /// one do without its paint ([`AppearanceItem::paints_without_input`]), as a Rasterize on white
    /// does on a stroke of no weight. A fill or stroke at 0% opacity paints nothing by itself.
    pub fn paints_members(&self) -> bool {
        self.has_drawn_fill() || self.has_drawn_stroke() || self.items.iter().any(AppearanceItem::paints_without_input)
    }
    /// Whether a fill or stroke with which a group or layer paints its members' shapes draws in a blend
    /// mode other than Normal. A stroke without a weight does only when it paints without input
    /// ([`AppearanceItem::paints_without_input`]).
    pub(crate) fn blends_on_members(&self) -> bool {
        let weightless = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
        let draws = |i: &AppearanceItem| i.visible() && !i.paint().is_none() && i.opacity() > 0.0 && (!weightless(i) || i.paints_without_input());
        self.items.iter().any(|i| i.blend() != BlendMode::Normal && draws(i))
    }
    /// Largest distance the painted area can extend beyond any geometry (see
    /// [`StrokeLayer::reach`]); paths measure their own with [`Self::stroked_bounds`].
    pub fn outset(&self) -> f64 {
        self.painted_strokes().map(StrokeLayer::reach).fold(self.fill_outset(), f64::max)
    }
    /// [`Self::outset`], without the miter spikes of the brushed strokes, for a measure to which their
    /// brush art is added ([`crate::SymbolBoxes::beside_brush_art`]).
    pub(crate) fn outset_beside_brush_art(&self) -> f64 {
        self.painted_strokes().map(StrokeLayer::reach_beside_brush_art).fold(self.fill_outset(), f64::max)
    }
    /// How far a visible contour fill grows past the path's own bounds.
    pub(crate) fn fill_outset(&self) -> f64 {
        self.contour_fills().map(ContourGradient::outset).fold(0.0, f64::max)
    }
    /// The contour gradients of the fills that draw, and of the hidden ones that Crop Marks go around
    /// ([`FillLayer::measure_for_marks`]).
    pub(crate) fn contour_fills(&self) -> impl Iterator<Item = ContourGradient> {
        self.items.iter().filter_map(|it| match it {
            AppearanceItem::Fill(f) if (f.visible || f.measure_for_marks) && f.opacity > 0.0 => f.paint.contour(),
            _ => None,
        })
    }
    /// Scale stroke weights, dash lengths and dash offsets (Scale Strokes & Effects).
    pub fn scale_strokes(&mut self, s: f64) {
        for i in &mut self.items {
            if let AppearanceItem::Stroke(st) = i {
                st.width *= s;
                if let Some(d) = &mut st.dash {
                    d.scale(s);
                }
            }
        }
    }
    /// Keeps the numbers of every stroke within their ranges ([`StrokeLayer::keep_in_range`]).
    pub fn keep_strokes_in_range(&mut self) {
        for i in &mut self.items {
            if let AppearanceItem::Stroke(st) = i {
                st.keep_in_range();
            }
        }
    }
    /// Scale the distance parameters of every effect (the object's and each fill's and stroke's)
    /// by `s` with `scale` (the effects catalogue knows which parameters are distances).
    pub fn scale_effects(&mut self, s: f64, scale: fn(&mut Effect, f64)) {
        let items = self.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
        for e in self.effects.iter_mut().chain(items) {
            scale(e, s);
        }
    }
    /// The id of Effect › SVG Filters' effect, whose `origin` parameter is a point of the document.
    pub const SVG_FILTER: &str = "svg.filter";

    /// Does any effect (the object's or a fill's or stroke's) hold an SVG filter?
    pub fn has_svg_filter(&self) -> bool {
        self.effects.iter().chain(self.items.iter().flat_map(|i| i.effects().iter())).any(|e| e.id == Self::SVG_FILTER)
    }

    /// Does the object have a visible Crop Marks effect, which draws its marks around the object
    /// even when no fill or stroke paints?
    pub fn has_crop_marks(&self) -> bool {
        self.effects.iter().any(|e| e.visible && e.id == crate::marks::CROP_MARKS)
    }

    /// Move the `origin` of every SVG filter effect (where its user space starts in the document)
    /// by `a`, as the object it is on moves.
    pub fn transform_svg_filters(&mut self, a: kurbo::Affine) {
        let items = self.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
        for e in self.effects.iter_mut().chain(items).filter(|e| e.id == Self::SVG_FILTER) {
            let at =
                |i: usize| e.params.get("origin").and_then(|o| o.get(i)).and_then(serde_json::Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0);
            let p = a * kurbo::Point::new(at(0), at(1));
            if p.x.is_finite() && p.y.is_finite() && e.params.is_object() {
                e.params["origin"] = serde_json::json!([p.x, p.y]);
            }
        }
    }

    /// Gradient paints of the fills and strokes.
    fn gradients_mut(&mut self) -> impl Iterator<Item = &mut vectorcraft_color::GradientPaint> {
        self.items.iter_mut().filter_map(|i| match i {
            AppearanceItem::Fill(FillLayer { paint: Paint::Gradient(g), .. })
            | AppearanceItem::Stroke(StrokeLayer { paint: Paint::Gradient(g), .. }) => Some(&mut **g),
            _ => None,
        })
    }

    // Include the original fill and stroke gradients retained for a print plate.
    fn drawing_gradients_mut(&mut self) -> impl Iterator<Item = &mut vectorcraft_color::GradientPaint> {
        self.items.iter_mut().flat_map(|item| {
            match item {
                AppearanceItem::Fill(fill) => {
                    let mut gradients = fill.drawing_gradients_mut();
                    [gradients.next(), gradients.next()]
                }
                AppearanceItem::Stroke(stroke) => {
                    let mut gradients = stroke.drawing_gradients_mut();
                    [gradients.next(), gradients.next()]
                }
            }
            .into_iter()
            .flatten()
        })
    }
    /// Gradient paints of the fills and strokes.
    pub(crate) fn gradients(&self) -> impl Iterator<Item = &vectorcraft_color::GradientPaint> {
        self.items.iter().filter_map(|i| match i {
            AppearanceItem::Fill(FillLayer { paint: Paint::Gradient(g), .. })
            | AppearanceItem::Stroke(StrokeLayer { paint: Paint::Gradient(g), .. }) => Some(&**g),
            _ => None,
        })
    }
    /// Gradient paints of the fills and strokes, with those kept for a print plate.
    pub fn drawing_gradients(&self) -> impl Iterator<Item = &vectorcraft_color::GradientPaint> {
        self.items
            .iter()
            .flat_map(|item| {
                let source = match item {
                    AppearanceItem::Fill(fill) => &fill.plate_source,
                    AppearanceItem::Stroke(stroke) => &stroke.plate_source,
                };
                std::iter::once(item.paint()).chain(source.as_deref())
            })
            .filter_map(|paint| match paint {
                Paint::Gradient(gradient) => Some(&**gradient),
                _ => None,
            })
    }
    /// Is `self` equal to `other`, placed gradients within rounding (1e-6 pt) of each other, as
    /// moving them between boxes leaves them?
    pub fn approx_eq(&self, other: &Appearance) -> bool {
        if self == other {
            return true;
        }
        let mut a = self.clone();
        for (g, o) in a.gradients_mut().zip(other.gradients()) {
            snap_gradient(g, o);
        }
        a == *other
    }
    /// Is this appearance, a graphic style's, the one of `object`, as [`Self::approx_eq`] compares
    /// them? A gradient of the object that is fitted to its bounds may also name a swatch where the
    /// style's names none.
    pub fn is_style_of(&self, object: &Appearance) -> bool {
        if self.approx_eq(object) {
            return true;
        }
        let mut style = self.clone();
        for (from, on) in style.items.iter_mut().zip(&object.items) {
            if let (Paint::Gradient(from), Paint::Gradient(on)) = (from.paint_mut(), on.paint())
                && from.swatch.is_none()
                && !on.is_placed()
            {
                from.swatch.clone_from(&on.swatch);
            }
        }
        style.approx_eq(object)
    }
    /// Does a fill or stroke carry a gradient whose placement `placed` is (some: placed in document
    /// space; none: fitted to the bounds on each render)?
    fn has_gradient(&self, placed: bool) -> bool {
        self.items.iter().any(|i| match i {
            AppearanceItem::Fill(FillLayer { paint: Paint::Gradient(g), .. })
            | AppearanceItem::Stroke(StrokeLayer { paint: Paint::Gradient(g), .. }) => g.is_placed() == placed,
            _ => false,
        })
    }
    /// Does a fill or stroke carry a gradient that is fitted to the bounds on each render?
    pub fn has_unplaced_gradient(&self) -> bool {
        self.has_gradient(false)
    }
    /// Does a fill or stroke carry a placed gradient (start and end in document space)?
    pub fn has_placed_gradient(&self) -> bool {
        self.has_gradient(true)
    }
    /// Does a fill or stroke carry a gradient that is drawn at a place in document space: a placed
    /// one, or a freeform gradient with points of its own whose vector is fitted to the bounds?
    /// Includes gradients kept for a separation plate.
    pub fn has_positioned_gradient(&self) -> bool {
        self.drawing_gradients().any(|g| g.is_placed() || g.has_freeform_points())
    }
    /// Fix unplaced gradients to their fit on `bounds` (the object's geometric bounds; strokes fit
    /// the stroke-inflated box), so they can follow transforms that refitting wouldn't reproduce.
    pub fn pin_gradients(&mut self, bounds: craft_geom::Rect) {
        for i in &mut self.items {
            match i {
                AppearanceItem::Fill(f) => {
                    for g in f.drawing_gradients_mut() {
                        g.pin(bounds);
                    }
                }
                AppearanceItem::Stroke(s) => {
                    let b = s.paint_bounds(bounds);
                    for g in s.drawing_gradients_mut() {
                        g.pin(b);
                    }
                }
            }
        }
    }
    /// Move placed gradients from an object whose geometric bounds are `from` to one whose bounds
    /// are `to`, keeping them at the same place relative to the box (strokes: relative to their
    /// stroke-inflated boxes, as they fit).
    pub fn rebase_gradients(&mut self, from: craft_geom::Rect, to: craft_geom::Rect) {
        for i in &mut self.items {
            match i {
                AppearanceItem::Fill(f) => {
                    for g in f.drawing_gradients_mut() {
                        g.rebase(from, to);
                    }
                }
                AppearanceItem::Stroke(s) => {
                    let (f, t) = (s.paint_bounds(from), s.paint_bounds(to));
                    for g in s.drawing_gradients_mut() {
                        g.rebase(f, t);
                    }
                }
            }
        }
    }
    /// Fit the gradients to the object's box again that `source`, the appearance this one was pinned
    /// and warped from, fits to it, each at the angle that the warp gave it. As in every fitted
    /// gradient, a radial one is round, or has its [`vectorcraft_color::GradientPaint::shape`],
    /// whatever the warp made of it.
    pub fn refit_gradients_of(&mut self, source: &Appearance) {
        for (g, fitted) in self.drawing_gradients_mut().zip(source.drawing_gradients()) {
            if !fitted.is_positioned() {
                let angle = g.geom.map_or(fitted.angle, |geom| geom.angle_deg());
                *g = vectorcraft_color::GradientPaint { angle, ..fitted.clone() };
            }
        }
    }
    /// [`Self::rebase_gradients`] keeping each gradient's angle
    /// ([`vectorcraft_color::GradientPaint::refit`]).
    pub(crate) fn refit_gradients(&mut self, from: craft_geom::Rect, to: craft_geom::Rect) {
        for i in &mut self.items {
            match i {
                AppearanceItem::Fill(f) => {
                    for g in f.drawing_gradients_mut() {
                        g.refit(from, to);
                    }
                }
                AppearanceItem::Stroke(s) => {
                    let (f, t) = (s.paint_bounds(from), s.paint_bounds(to));
                    for g in s.drawing_gradients_mut() {
                        g.refit(f, t);
                    }
                }
            }
        }
    }
    /// Map placed gradients through `a`.
    pub fn transform_gradients(&mut self, a: craft_geom::Affine) {
        for g in self.drawing_gradients_mut() {
            g.transform(a);
        }
    }
    /// Envelope Options → Distort Linear Gradients: bend the linear gradients of an object whose
    /// geometric bounds are `bounds` with a warp, given its local affine approximation at a point
    /// (taken at the middle of each gradient's vector). Unplaced ones are fixed to their fit first;
    /// other gradients stay as they are.
    pub fn warp_linear_gradients(&mut self, bounds: craft_geom::Rect, near: &dyn Fn(craft_geom::Point) -> craft_geom::Affine) {
        let warp = |g: &mut vectorcraft_color::GradientPaint, bounds| {
            if g.gradient.kind == vectorcraft_color::GradientKind::Linear {
                g.pin(bounds);
                if let Some(geom) = g.geom {
                    g.transform(near(geom.start.midpoint(geom.end)));
                }
            }
        };
        for i in &mut self.items {
            match i {
                AppearanceItem::Fill(f) => {
                    for g in f.drawing_gradients_mut() {
                        warp(g, bounds);
                    }
                }
                AppearanceItem::Stroke(s) => {
                    let b = s.paint_bounds(bounds);
                    for g in s.drawing_gradients_mut() {
                        warp(g, b);
                    }
                }
            }
        }
    }
    /// Map placed gradients through a warp, given its local affine approximation at a point (taken
    /// at each gradient's center: the start of a radial, conic or diamond, the middle of a linear
    /// vector).
    /// Freeform points each follow the warp at their own position.
    pub fn warp_gradients(&mut self, near: &dyn Fn(craft_geom::Point) -> craft_geom::Affine) {
        for g in self.drawing_gradients_mut() {
            let freeform = g.freeform.take();
            if let Some(geom) = g.geom {
                let c = if g.gradient.kind.is_centered() { geom.start } else { geom.start.midpoint(geom.end) };
                g.transform(near(c));
            }
            g.freeform = freeform.map(|mut f| {
                f.map_points(|p| near(p) * p);
                f
            });
        }
    }
}

impl Appearance {
    /// Is any fill, stroke or effect (the object's or an item's) hidden?
    pub fn has_hidden(&self) -> bool {
        let hidden = |fx: &[Effect]| fx.iter().any(|e| !e.visible);
        hidden(&self.effects) || self.items.iter().any(|i| !i.visible() || hidden(i.effects()))
    }

    /// Make every hidden fill, stroke and effect visible (Show All Hidden Attributes). Returns
    /// whether anything was hidden.
    pub fn show_all(&mut self) -> bool {
        let had = self.has_hidden();
        let show = |fx: &mut Vec<Effect>| fx.iter_mut().for_each(|e| e.visible = true);
        show(&mut self.effects);
        for i in &mut self.items {
            match i {
                AppearanceItem::Fill(f) => f.visible = true,
                AppearanceItem::Stroke(s) => s.visible = true,
            }
            show(i.effects_mut());
        }
        had
    }

    /// The effects that the group of the art of an object with this appearance carries, for an object
    /// that is no group or layer ([`Effect::goes_on_art`]).
    pub fn effects_on_art(&self) -> Vec<Effect> {
        self.effects.iter().filter(|e| e.goes_on_art()).cloned().collect()
    }
}

/// The contents slot: where a group's or layer's members (type: its characters) paint among the
/// object's own fills and strokes.
impl Appearance {
    /// How many items paint below the contents (the Contents/Characters row sits above them).
    pub fn contents_at(&self) -> usize {
        self.contents_index.unwrap_or(0).min(self.items.len())
    }
    /// Put the contents above the bottom `k` items (clamped; 0, all items above, is stored as `None`).
    pub fn set_contents_at(&mut self, k: usize) {
        let k = k.min(self.items.len());
        self.contents_index = (k > 0).then_some(k);
    }
    /// The items painted below the contents and those painted above them.
    pub fn split_contents(&self) -> (&[AppearanceItem], &[AppearanceItem]) {
        self.items.split_at(self.contents_at())
    }
    /// Insert `item` at paint-order index `at` (clamped). The contents stay between the same items;
    /// an item landing right above them joins the item below it (below the contents if that one is).
    pub fn insert_item(&mut self, at: usize, item: AppearanceItem) {
        let k = self.contents_at();
        let at = at.min(self.items.len());
        self.items.insert(at, item);
        if at < k || (at == k && k > 0) {
            self.set_contents_at(k + 1);
        }
    }
    /// Remove item `i` (if it exists), keeping the contents between the same items.
    pub fn remove_item(&mut self, i: usize) -> Option<AppearanceItem> {
        let k = self.contents_at();
        (i < self.items.len()).then(|| {
            let it = self.items.remove(i);
            if i < k {
                self.set_contents_at(k - 1);
            }
            it
        })
    }
    /// Move item `from` to paint-order index `to` (clamped) and return where it landed, or `None`
    /// when there is no item `from`. The contents stay between the same other items, and the moved
    /// item keeps its side of them when it lands right next to them.
    pub fn move_item(&mut self, from: usize, to: usize) -> Option<usize> {
        let k = self.contents_at();
        let below = from < k;
        let it = self.remove_item(from)?;
        let others_below = self.contents_at();
        let to = to.min(self.items.len());
        self.items.insert(to, it);
        let now_below = if below { to <= others_below } else { to < others_below };
        self.set_contents_at(others_below + usize::from(now_below));
        Some(to)
    }
    /// Move items `from` (ascending paint-order indices, no repeats) as one block, in their order,
    /// so the lowest lands at `to` (clamped); returns it. The contents stay between the same unmoved
    /// items; a block landing right at them keeps its lowest item's side. None (and nothing changed)
    /// when an index is missing.
    pub fn move_items(&mut self, from: &[usize], to: usize) -> Option<usize> {
        let (&first, _) = from.split_first()?;
        if from.iter().any(|i| *i >= self.items.len()) {
            return None;
        }
        let below = first < self.contents_at();
        // From the top down, so the lower indices stay valid; then back in order.
        let mut block: Vec<AppearanceItem> = from.iter().rev().filter_map(|&i| self.remove_item(i)).collect();
        block.reverse();
        let others_below = self.contents_at();
        let to = to.min(self.items.len());
        let m = block.len();
        self.items.splice(to..to, block);
        let now_below = if below { to <= others_below } else { to < others_below };
        self.set_contents_at(others_below + if now_below { m } else { 0 });
        Some(to)
    }
}

/// The most fills, strokes or effects a stack may have to be matched against another's
/// ([`align`]); a larger stack shares nothing with the others.
pub const MAX_ALIGNED: usize = 1024;

/// Where each entry of `first` is in `other`: the entries equal in both (`same`), matched in their
/// stacking order (a longest common subsequence, so the matches never cross), by index into
/// `other`; `None` where `other` has no equal entry left for it.
pub fn align<T>(first: &[T], other: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<Option<usize>> {
    align_weighted(first, other, |a, b| u32::from(same(a, b)))
}

/// [`align`] with a `weight` for each pair of entries, 0 for two that don't match: the matches with the
/// greatest total weight.
fn align_weighted<T>(first: &[T], other: &[T], weight: impl Fn(&T, &T) -> u32) -> Vec<Option<usize>> {
    let (n, m) = (first.len(), other.len());
    let mut out = vec![None; n];
    if n == 0 || m == 0 || n > MAX_ALIGNED || m > MAX_ALIGNED {
        return out;
    }
    // `best[i][j]`: the greatest weight of a match of `first[i..]` and `other[j..]`.
    let w = m + 1;
    let mut best = vec![0u32; (n + 1) * w];
    let pair = |i: usize, j: usize| first.get(i).zip(other.get(j)).map_or(0, |(a, b)| weight(a, b));
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let at = |a: usize, b: usize| best.get(a * w + b).copied().unwrap_or(0);
            let skip = at(i + 1, j).max(at(i, j + 1));
            let here = match pair(i, j) {
                0 => skip,
                weight => skip.max(at(i + 1, j + 1).saturating_add(weight)),
            };
            if let Some(c) = best.get_mut(i * w + j) {
                *c = here;
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let at = |a: usize, b: usize| best.get(a * w + b).copied().unwrap_or(0);
        match pair(i, j) {
            weight if weight > 0 && at(i, j) == at(i + 1, j + 1).saturating_add(weight) => {
                if let Some(o) = out.get_mut(i) {
                    *o = Some(j);
                }
                i += 1;
                j += 1;
            }
            _ if at(i + 1, j) >= at(i, j + 1) => i += 1,
            _ => j += 1,
        }
    }
    out
}

/// [`align`] by equality. Equal stacks already have a full order-preserving match, even with repeated
/// rows; they keep the same stack-size limit.
fn align_equal<T: PartialEq>(first: &[T], other: &[T]) -> Vec<Option<usize>> {
    if first.len() <= MAX_ALIGNED && first == other { (0..first.len()).map(Some).collect() } else { align(first, other, |a, b| a == b) }
}

/// Where each effect of `first` is in `other`, in stacking order ([`align`]). Two lists of the same rows
/// ([`Effect::same_row`]) match row by row. In others as many rows match as can, and of the ways to match
/// that many, the one with the most equal effects.
pub fn align_effects(first: &[Effect], other: &[Effect]) -> Vec<Option<usize>> {
    // One more row outweighs an equal effect in every row.
    const ROW: u32 = 2 * MAX_ALIGNED as u32;
    if first.len() <= MAX_ALIGNED && first.len() == other.len() && first.iter().zip(other).all(|(a, b)| a.same_row(b)) {
        return (0..first.len()).map(Some).collect();
    }
    align_weighted(first, other, |a, b| if a.same_row(b) { ROW + u32::from(a == b) } else { 0 })
}

/// What several objects' appearances share, as the Appearance panel lists a mixed selection: the
/// fills and strokes, and the object-level effects ([`Effect::same_row`]), that every one of them has
/// an equal copy of, in stacking order ([`align`]), each with where it is in every object's own stack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedStack {
    /// Each shared fill or stroke, in the first object's paint order: its index in each object's
    /// `items` (the first object's first).
    pub items: Vec<Vec<usize>>,
    /// Each shared object-level effect: its index in each object's `effects`.
    pub effects: Vec<Vec<usize>>,
}

impl SharedStack {
    /// The rows `appearances` share (see [`SharedStack`]). One appearance shares all of itself.
    pub fn of(appearances: &[&Appearance]) -> Self {
        let Some((first, rest)) = appearances.split_first() else { return Self::default() };
        fn shared(len: usize, maps: &[Vec<Option<usize>>]) -> Vec<Vec<usize>> {
            (0..len)
                .filter_map(|i| {
                    let mut at = vec![i];
                    for m in maps {
                        at.push((*m.get(i)?)?);
                    }
                    Some(at)
                })
                .collect()
        }
        Self {
            items: shared(first.items.len(), &rest.iter().map(|a| align_equal(&first.items, &a.items)).collect::<Vec<_>>()),
            effects: shared(first.effects.len(), &rest.iter().map(|a| align_effects(&first.effects, &a.effects)).collect::<Vec<_>>()),
        }
    }

    /// Where the first object's fill or stroke `first` is in object `k`'s stack, when it is shared.
    pub fn item_in(&self, first: usize, k: usize) -> Option<usize> {
        self.items.iter().find(|at| at.first() == Some(&first))?.get(k).copied()
    }

    /// Where the first object's object-level effect `first` is in object `k`'s effects, when shared.
    pub fn effect_in(&self, first: usize, k: usize) -> Option<usize> {
        self.effects.iter().find(|at| at.first() == Some(&first))?.get(k).copied()
    }

    /// Is the first object's fill or stroke `i` shared?
    pub fn has_item(&self, i: usize) -> bool {
        self.items.iter().any(|at| at.first() == Some(&i))
    }

    /// Is the first object's object-level effect `k` shared?
    pub fn has_effect(&self, k: usize) -> bool {
        self.effects.iter().any(|at| at.first() == Some(&k))
    }
}

#[cfg(test)]
mod tests;
