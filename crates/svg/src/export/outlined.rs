//! Inner Glow and Feather on art that its strokes make larger than its outline, that leaves a part of it
//! clear, or that holds a shadow, glow, blur or Feather of its own. The canvas starts both effects at the
//! outline of the path, and a filter only has the alpha of all that the art paints. These are written
//! from a silhouette of the outline instead: a Feather as a mask around the art, and an Inner Glow as a
//! path over it. Import turns both back into the one filter that other art gets ([`crate::import`]),
//! except the mask of a Feather with the wide fade.

use super::drawn::DrawnPlace;
use super::glow::glow_paint;
use super::nodes::{MASK, doc_path, node_appearances, preserves_stroke_width, visible_compound_paths};
use super::paint::{blur_filter, blur_room, feather_fade, filters_paint_silhouette, pixel_gradient, wide_feather_filter};
use super::{
    AppearanceItem, Arc, BezPath, BlendMode, CharStyle, FillRule, Node, NodeKind, Paint, PathData, Props, Rect, StrokeAlign, StrokeLayer, Writer,
    blend_css, fmt_num, stroke,
};
use crate::import::FROM_OUTLINE;
use vectorcraft_doc::{TextObject, TextRun};
use vectorcraft_effects::{PixelFx, RasterFx};

/// The attribute on the group of an effect that is written from the outline of its art. Its value is
/// [`outlined_as`] of [`GLOW`] or [`FEATHER`] for one that reopens live, or [`KEPT`].
pub(crate) const OUTLINED: &str = "data-vc-outlined";
/// The last element of the group is the silhouette, with the filter that paints the glow.
pub(crate) const GLOW: &str = "glow";
/// The group is masked by the silhouette, with the filter that fades it. The group in it has the blur.
pub(crate) const FEATHER: &str = "feather";
/// The effect reopens with its silhouette, mask and filters, as no live effect would look the same.
const KEPT: &str = "kept";

/// The fill of the silhouette of a [`GLOW`], whose filter reads its alpha alone.
const GLOW_FILL: &str = "#000";
/// The fill of the silhouette in a mask, which shows the art where it is opaque.
const MASK_FILL: &str = "#fff";

/// The warning for a stroked image with an Inner Glow, which on the canvas shows only inside the frame.
const IMAGE_GLOW: &str = "an Inner Glow on an image with a stroke also covers the part of the stroke outside the image";

/// A group opened around an object for one of its effects.
#[derive(Default)]
pub(super) struct EffectGroup {
    /// The element that goes over the art, at the end of the group.
    over: Option<String>,
    /// Whether SVG keeps the art in the group from blending with the art below it.
    pub(super) isolates: bool,
}

impl EffectGroup {
    /// A group with a filter or a mask.
    pub(super) fn isolated() -> Self {
        Self { over: None, isolates: true }
    }
}

/// The value of [`OUTLINED`] for an effect of `kind` that the elements with the text `parts` draw: the
/// text of a filter or a mask is what follows its id. Import compares it, so an effect that another
/// program changed stays as it is. Link IDs and class values are finalized after hashing. Import
/// checks the linked parts and the CSS declarations.
pub(crate) fn outlined_as(kind: &str, parts: &[&str]) -> String {
    format!("{kind} {:x}", crate::fnv1a(outline_hash_text(&parts.join("\n")).as_bytes()))
}

/// The text with empty link IDs and class values.
fn outline_hash_text(text: &str) -> String {
    fn empty_values(text: &str, start: &str, end: char) -> String {
        let mut pieces = text.split(start);
        let mut out = pieces.next().unwrap_or_default().to_string();
        for piece in pieces {
            out.push_str(start);
            out.push_str(piece.find(end).map_or(piece, |at| &piece[at..]));
        }
        out
    }
    empty_values(&empty_values(text, " class=\"", '"'), "url(#", ')')
}

/// The silhouette that the effects of an object start at.
pub(super) struct Silhouette {
    /// Its path data.
    d: String,
    /// Whether its path has the even-odd fill rule.
    even_odd: bool,
    /// Whether the art that import makes of the file has this outline too, so that a live effect on it
    /// looks as the file does.
    reopens: bool,
}

impl Silhouette {
    /// The attributes of its path.
    fn shape(&self) -> String {
        format!("d=\"{}\"{}", self.d, if self.even_odd { " fill-rule=\"evenodd\"" } else { "" })
    }

    /// The attribute, after a space, of the group of an effect of `kind` that `parts` draw from it
    /// ([`outlined_as`]).
    fn mark(&self, kind: &str, parts: &[&str]) -> String {
        let value = if self.reopens { outlined_as(kind, parts) } else { KEPT.to_string() };
        format!(" {OUTLINED}=\"{value}\"")
    }
}

/// One of the raster effects of an object.
#[derive(Clone, Copy)]
pub(super) struct ListedFx<'a> {
    /// All raster effects of the object, in the order they apply.
    pub(super) fx: &'a [RasterFx],
    /// The index of the effect in `fx`.
    pub(super) at: usize,
}

/// Does `f` start at the outline of the art and change how the art looks?
fn starts_at_outline(f: &RasterFx) -> bool {
    match f {
        RasterFx::InnerGlow { opacity, .. } => *opacity > 0.0,
        RasterFx::Feather { radius, .. } => *radius > 0.0,
        _ => false,
    }
}

/// Does `t` draw more than its characters, whose outlines are all that the effects of type start at? The
/// file can have the bars, the ruby, the inline graphics and the type path as art of their own, which is
/// in the outline of what reopens.
fn draws_past_characters(t: &TextObject) -> bool {
    let more = |r: &TextRun| r.inline.is_some() || r.style.underline || r.style.strikethrough;
    t.type_path_paint.is_some() || !t.ruby.is_empty() || t.runs.iter().any(more)
}

impl Writer<'_> {
    /// The outline for Inner Glows and Feathers on art whose stroke changes its shape or that holds
    /// a shadow, glow, blur, Feather or SVG filter. The outline must enclose an area.
    /// [`Self::open_outlined`] checks whether an earlier effect on `n` changes the silhouette.
    pub(super) fn silhouette(&self, n: &Node, fx: &[RasterFx]) -> Option<Silhouette> {
        // The marks and the dots are drawn with the effects, and neither is in the outline.
        let own_art = vectorcraft_effects::has_outer_crop_marks(n) || vectorcraft_effects::addons::halftone::has_halftone(n);
        if own_art || !fx.iter().any(starts_at_outline) || !(self.strays_from_outline(n) || self.holds_reshaped_art(n)) {
            return None;
        }
        let mut art = n.clone();
        vectorcraft_effects::pin_transforms(&mut art);
        // SVG has no filter for a Rasterize effect, whose image on white has an outline of its own.
        art.appearance.effects.retain(|e| e.id != vectorcraft_effects::RASTERIZE);
        // Characters are placed after the inline graphics before them, as they are where they are written.
        let art = Arc::new(art);
        let art = self.doc.inline_resolved_art(&art).unwrap_or(art);
        let (outline, rule) = vectorcraft_render::drawn_outline_with(&self.symbol_lookup.unmeasured(), &art)?;
        if !vectorcraft_effects::preview::encloses_area(&outline, rule) {
            return None;
        }
        Some(Silhouette {
            d: self.path_d(&PathData::from_bezpath(&outline), self.xf),
            even_odd: rule == FillRule::EvenOdd,
            reopens: !self.writes_other_shapes(n) && !self.holds_dropped_outline(n),
        })
    }

    /// Is a fill or stroke in the art of `n` written as other shapes than the path it is on, such as a
    /// stroke with a width profile as its filled outline, or a contour gradient as an image?
    fn writes_other_shapes(&self, n: &Node) -> bool {
        let mut art = n.clone();
        art.opacity = 1.0;
        let reshapes = |i: &AppearanceItem| i.effects().iter().any(|e| e.visible && !vectorcraft_effects::is_raster(&e.id));
        self.holds_painted(&[&art], |c| {
            let path = match &c.kind {
                NodeKind::Path { path, .. } => path.to_bezpath(),
                NodeKind::Compound { children, .. } => doc_path(&visible_compound_paths(children).map(|(_, path)| path).collect::<Vec<_>>()),
                NodeKind::SymbolInstance { xf, .. } if !preserves_stroke_width(*xf) => return true,
                NodeKind::Text(t) if draws_past_characters(t) => return true,
                _ => BezPath::new(),
            };
            let outlined = |s: &StrokeLayer| s.brush.is_some() || pixel_gradient(&s.paint, false).is_some() || stroke::writes_outline(&path, s);
            let pixels = |fill: &Paint| pixel_gradient(fill, true).is_some();
            let other = |i: &AppearanceItem| match i {
                AppearanceItem::Stroke(s) => reshapes(i) || outlined(s),
                AppearanceItem::Fill(_) => reshapes(i) || pixels(i.paint()),
            };
            let other_type = |st: &CharStyle| pixels(&st.fill) || st.has_stroke() && (self.opts.outline_text || outlined(&st.stroke_layer()));
            node_appearances(c).any(|ap| ap.items.iter().any(|i| self.item_draws(i, DrawnPlace::default()) && other(i)))
                || !self.drawn_styles(c, other_type).is_empty()
        })
    }

    /// Does a stroke in the art of `n` paint outside the outline of its path, or alone in it?
    fn strays_from_outline(&self, n: &Node) -> bool {
        // The object's own opacity applies after its effects.
        let mut art = n.clone();
        art.opacity = 1.0;
        let strays = |items: &[AppearanceItem], closed: bool| {
            let drawn = || items.iter().filter(|i| self.item_draws(i, DrawnPlace::default()));
            let filled = drawn().any(AppearanceItem::is_fill);
            drawn().any(|i| matches!(i, AppearanceItem::Stroke(s) if !filled || !closed || s.align != StrokeAlign::Inside || s.brush.is_some()))
        };
        self.holds_painted(&[&art], |c| {
            let closed = match &c.kind {
                NodeKind::Path { path, .. } => path.is_closed(),
                NodeKind::Compound { children, .. } => visible_compound_paths(children).all(|(_, path)| path.is_closed()),
                _ => true,
            };
            node_appearances(c).any(|ap| strays(&ap.items, closed))
                || !self.drawn_styles(c, |st| st.has_stroke() && (st.fill.is_none() || st.stroke_layer().align != StrokeAlign::Inside)).is_empty()
        })
    }

    /// Does the art of `n` hold a shadow, glow, blur, Feather or SVG filter that the file has, such as on a
    /// member or a fill? Its alpha is then not the outline. An image is left out: its Inner Glow follows its
    /// pixels.
    fn holds_reshaped_art(&self, n: &Node) -> bool {
        let reshapes = |f: &RasterFx| matches!(f, RasterFx::Pixel(PixelFx::Svg(_))) || filters_paint_silhouette(std::slice::from_ref(f));
        !matches!(n.kind, NodeKind::Image(_)) && self.filter_input_holds(n, None, reshapes)
    }

    /// Opens the groups that draw the effect `listed` of `n` from `silhouette`, with `region` for its
    /// filters, the outermost first. That one takes `fade` and `mixes` as [`Writer::open_effect`]
    /// has them. `None`, with nothing written, for an effect that a filter of the art draws.
    pub(super) fn open_outlined(
        &mut self,
        n: &Node,
        listed: ListedFx,
        silhouette: &Silhouette,
        region: Rect,
        fade: &mut Option<Props>,
        mixes: &str,
    ) -> Option<Vec<EffectGroup>> {
        let f = listed.fx.get(listed.at).filter(|f| starts_at_outline(f))?;
        // After an effect that spreads or fades the art, the next one follows what that one painted.
        if filters_paint_silhouette(listed.fx.get(..listed.at)?) {
            return None;
        }
        let shape = silhouette.shape();
        let around = blur_room(f);
        let region = self.rect_attrs(region.inflate(around, around));
        // Writes a filter, and gives its id and its text after that.
        let filter = |w: &mut Self, more: &str, body: &str| {
            let id = w.fresh_id("filter");
            let text =
                format!(" filterUnits=\"userSpaceOnUse\"{region} {FROM_OUTLINE}=\"true\"{more} color-interpolation-filters=\"sRGB\">{body}</filter>");
            w.def(1, &format!("<filter id=\"{id}\"{text}"));
            (id, text)
        };
        let (fades, blurs) = match f {
            RasterFx::InnerGlow { mode, opacity, blur, color, center } => {
                if matches!(n.kind, NodeKind::Image(_)) {
                    // The canvas takes the glow of an image from its pixels.
                    self.warn(IMAGE_GLOW);
                    return None;
                }
                self.note_color(color, None);
                let flood = format!("<feFlood flood-color=\"{}\" flood-opacity=\"{}\"/>", color.to_hex(), fmt_num(f64::from(*opacity), 3));
                let mut blend = Props::new();
                let mut recorded = String::new();
                if *mode != BlendMode::Normal {
                    blend.push(("mix-blend-mode", blend_css(*mode).into()));
                    recorded = format!(" {}=\"{}\"", crate::import::BLEND, blend_css(*mode));
                }
                let (id, text) = filter(self, &recorded, &glow_paint(*blur, *center, &flood, None));
                let blend = self.attrs(&blend);
                let over = format!("<path {shape} fill=\"{GLOW_FILL}\" pointer-events=\"none\" filter=\"url(#{id})\"{blend}/>");
                let mut fade = fade.take();
                // The glow blends in an isolated object, and the group is all that holds both.
                if let Some(props) = fade.as_mut().filter(|_| n.isolate) {
                    props.push(("isolation", "isolate".into()));
                }
                let isolates = fade.as_ref().is_some_and(|props| !props.is_empty());
                self.open_effect(n, &silhouette.mark(GLOW, &[&text, &over]), fade, mixes);
                return Some(vec![EffectGroup { over: Some(over), isolates }]);
            }
            RasterFx::Feather { radius, wide: true } => (wide_feather_filter(*radius), None),
            RasterFx::Feather { radius, .. } => {
                let inside = "<feComposite in=\"SourceGraphic\" in2=\"fade\" operator=\"in\"/>";
                (format!("{}{inside}", feather_fade(*radius)), Some(blur_filter(*radius, false)))
            }
            _ => return None,
        };
        let (fades, fades_text) = filter(self, "", &fades);
        let mask = self.fresh_id("mask");
        let mask_text = format!(" {MASK}{region}><path {shape} fill=\"{MASK_FILL}\" filter=\"url(#{fades})\"/></mask>");
        self.def(1, &format!("<mask id=\"{mask}\"{mask_text}"));
        let blurs = blurs.map(|blurs| filter(self, "", &blurs));
        let mark = match &blurs {
            Some((_, blurs_text)) => silhouette.mark(FEATHER, &[&fades_text, &mask_text, blurs_text]),
            // Import has no live effect for the wide fade, so the mask stays one there.
            None => format!(" {OUTLINED}=\"{KEPT}\""),
        };
        self.open_effect(n, &format!("{mark} mask=\"url(#{mask})\""), fade.take(), mixes);
        let mut groups = vec![EffectGroup::isolated()];
        if let Some((blurs, _)) = blurs {
            self.open_effect(n, &format!(" filter=\"url(#{blurs})\""), None, "");
            groups.push(EffectGroup::isolated());
        }
        Some(groups)
    }

    /// The attributes of a filter's or a mask's region `r`.
    pub(super) fn rect_attrs(&self, r: Rect) -> String {
        format!(" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", self.num(r.x0), self.num(r.y0), self.num(r.width()), self.num(r.height()))
    }

    /// Closes `groups`, opened in this order.
    pub(super) fn close_effects(&mut self, groups: Vec<EffectGroup>) {
        for group in groups.into_iter().rev() {
            if let Some(over) = group.over {
                self.line(&over);
            }
            self.depth -= 1;
            self.line("</g>");
        }
    }
}
