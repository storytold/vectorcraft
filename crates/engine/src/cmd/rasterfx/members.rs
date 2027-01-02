//! The blend modes that one image of a group, a layer, a symbol instance or a live object loses
//! because of the art in it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use craft_geom::{Point, Rect};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{AppearanceItem, Document, Knockout, Node, NodeKind, PlacedDocument, TextObject, TextRun};
use vectorcraft_render::effects::{self, RasterFx};

use super::{blended_inner_glow, is_container, loses_blend, see_through, soft_edges, translucent};

/// Does an image of `n` and the art in it lose a blend mode because of that art? The canvas blends the
/// members of an object that neither isolates its blending nor has effects that draw it as pixels with
/// the art behind the object. An Inner Glow of the object with a blend mode blends with that art too,
/// where the members let it show. [`super::image_loses_blend`] looks at what `n` has itself. An
/// image among the members can show the art behind it through transparent pixels. JPEGs and images
/// with missing or undecodable pixels count as opaque. Art that shows only an opaque member under it
/// counts as if it showed what is behind the object, but for an opaque background of a placed
/// document. An image counts as such a background only when its decoded pixels are known to be opaque
/// ([`background`]). A mesh shows the art behind it through points that are not opaque.
pub(crate) fn members_lose_blend(doc: &Document, n: &Node) -> bool {
    if n.isolate || paints_itself(n) {
        return false;
    }
    let own = effects::raster_effects(&n.appearance.effects);
    let looks = Looks { glow: blended_inner_glow(&own) && !white_background(&own), direct: draws_directly(&own) };
    Members { doc, seen: HashSet::new(), files: HashMap::new(), changed_left: 1_000, transparency: HashMap::new() }.inside(n, looks)
}

/// What an object is looked at for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Looks {
    /// Paint through which the art behind the object shows, under an Inner Glow with a blend mode.
    glow: bool,
    /// Blend modes that reach the art behind the object.
    direct: bool,
}

struct Members<'a> {
    doc: &'a Document,
    /// The symbols looked in already, which bounds the work on symbols in symbols.
    seen: HashSet<(&'a str, Looks)>,
    /// Whether an opaque background covers the frame of each placed document looked in already, by its
    /// key, as copies show the same art.
    files: HashMap<String, bool>,
    /// How many more instances that change their symbol's art are looked in. One past them counts as art
    /// that has what is looked for.
    changed_left: usize,
    /// Image transparency by shared blob bytes for this traversal.
    transparency: HashMap<*const Vec<u8>, bool>,
}

impl Members<'_> {
    /// Does a member of `n`, or of the symbol that `n` places, have what `looks` asks for?
    fn inside(&mut self, n: &Node, looks: Looks) -> bool {
        // An opaque fill of a group covers the shapes of its members. That of a symbol instance tints them.
        let looks = Looks { glow: looks.glow && !(is_container(n) && n.appearance.items.iter().any(covers)), ..looks };
        if !looks.glow && !looks.direct {
            return false;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            let Some(symbol) = self.doc.symbols.iter().find(|s| s.name == *symbol) else { return false };
            // The root of a symbol's art draws whether it is visible or not.
            if n.extras().symbol_overrides.is_empty() {
                return self.seen.insert((symbol.name.as_str(), looks)) && self.shown(&symbol.art, looks);
            }
            let Some(left) = self.changed_left.checked_sub(1) else { return true };
            self.changed_left = left;
            return self.shown(&vectorcraft_render::instance_art(&symbol.art, n), looks);
        }
        if let NodeKind::PlacedDocument(p) = &n.kind {
            return self.placed(n, p, looks);
        }
        // A mesh paints all of its outline, with the opacity of its points.
        if let NodeKind::Mesh(m) = &n.kind {
            return looks.glow && m.points.iter().any(|p| p.opacity < 1.0);
        }
        let Some(clip) = n.clipping_path() else {
            return n.children().into_iter().flatten().any(|c| c.visible && self.shown(c, looks));
        };
        let looks = if clip.visible {
            // The path paints its fill behind the members and its stroke over them.
            let paint = clip.clip_paint();
            let opaque = |fill: &Node| fill.opacity >= 1.0 && !masked(fill) && fill.appearance.items.iter().any(covers);
            let looks = Looks { glow: looks.glow && !paint.fill.as_ref().is_some_and(opaque), ..looks };
            let over = Looks { glow: false, ..looks };
            for (part, looks) in [(paint.background, looks), (paint.fill, looks), (paint.stroke, over)] {
                let Some(mut part) = part else { continue };
                part.set_clipping_path(false);
                if self.shown(&part, looks) {
                    return true;
                }
            }
            looks
        } else {
            looks
        };
        n.children_over_clipping_path().skip(1).any(|c| c.visible && self.shown(c, looks))
    }

    /// Does the art of the placed document `p` that `n` is have what `looks` asks for? An Inner Glow
    /// paints in the whole frame of the document, so art without an opaque background shows what is
    /// behind it there.
    fn placed(&mut self, n: &Node, p: &PlacedDocument, looks: Looks) -> bool {
        // A file in `files` has no blend modes that reach the art behind it.
        if let Some(covered) = self.files.get(&p.key) {
            return looks.glow && !covered;
        }
        let Some(read) = p.art_read(Some(self.doc)).0 else { return false };
        let covered = background(&read.doc, read.shown_art(), read.frame);
        self.files.insert(p.key.clone(), covered);
        !covered && (looks.glow || p.art_in(n, Some(self.doc)).iter().any(|art| self.inside(art, looks)))
    }

    /// Does `n`, a visible object, or an object in it have what `looks` asks for?
    fn shown(&mut self, n: &Node, looks: Looks) -> bool {
        if n.is_template() || n.is_guide() || n.opacity <= 0.0 || unpainted(n) {
            return false;
        }
        if looks.direct && (n.blend != BlendMode::Normal || loses_blend(n)) {
            return true;
        }
        let own = effects::raster_effects(&n.appearance.effects);
        if looks.glow && (n.opacity < 1.0 || soft_edges(&own) || masked(n)) {
            return true;
        }
        // An Inner Glow of `n` with a blend mode blends with the art behind the object as well.
        let reaches = looks.direct && !n.isolate;
        let glow = (looks.glow || (reaches && blended_inner_glow(&own))) && !white_background(&own);
        let looks = Looks { glow, direct: reaches && draws_directly(&own) };
        if paints_itself(n) { looks.glow && self.shows_behind(n) } else { self.inside(n, looks) }
    }

    /// Does `n`, a path, a compound path, type or an image, show the art behind it inside its outline? A
    /// stroke does not cover that outline.
    fn shows_behind(&mut self, n: &Node) -> bool {
        if n.appearance.items.iter().any(covers) {
            return false;
        }
        let painted = n.appearance.items.iter().any(effects::paints);
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => painted,
            NodeKind::Text(t) => {
                let mut fills = drawn_runs(t).map(|r| &r.style.fill).filter(|fill| !fill.is_none()).peekable();
                let characters = fills.peek().is_some();
                fills.any(see_through) || drawn_runs(t).any(stroked_only) || (painted && !characters)
            }
            NodeKind::Image(im) => self.doc.image_blob(im).is_some_and(|blob| {
                blob.mime != "image/jpeg" && *self.transparency.entry(Arc::as_ptr(&blob.bytes)).or_insert_with(|| blob.has_transparency())
            }),
            _ => false,
        }
    }
}

/// The runs of `t` that draw something. Spaces, tabs and line breaks draw only their underline or
/// strikethrough, and a tab the leader of its tab stop in the paint of its run. When any tab stop of
/// `t` has a leader, all its tabs count.
pub(super) fn drawn_runs(t: &TextObject) -> impl Iterator<Item = &TextRun> {
    let leaders = t.para_styles().any(|p| p.tabs.iter().any(|s| !s.leader.is_empty()));
    let marks = move |c: char| (leaders && c == '\t') || (!c.is_whitespace() && !c.is_control());
    t.runs.iter().filter(move |r| r.style.underline || r.style.strikethrough || r.text.chars().any(marks))
}

/// Do the characters of `run` have a stroke and no fill? The paint of a run does not apply to an inline
/// graphic.
pub(super) fn stroked_only(run: &TextRun) -> bool {
    run.inline.is_none() && run.style.fill.is_none() && run.style.has_stroke()
}

/// Does `n`, or an object in it, paint all of `frame` opaquely over what is behind the art? It counts
/// where no transparency, mask or effect changes it, as one path with straight sides or one image. The
/// members of a knockout group do not count, as those above them cut through them.
fn background(doc: &Document, n: &Node, frame: Rect) -> bool {
    let plain = n.visible && n.opacity >= 1.0 && n.blend == BlendMode::Normal && !masked(n) && !n.is_template() && !n.is_guide();
    if !plain || n.knockout == Knockout::On || n.appearance.effects.iter().any(|e| e.visible) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let unchanged = |item: &AppearanceItem| covers(item) && item.blend() == BlendMode::Normal && !item.effects().iter().any(|e| e.visible);
            n.appearance.items.iter().any(unchanged) && fills_box(n, frame)
        }
        NodeKind::Image(im) => {
            let [_, b, c, ..] = im.xf.as_coeffs();
            let upright = b == 0.0 && c == 0.0;
            let area = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)));
            upright && holds(area, frame) && doc.image_blob(im).is_some_and(|blob| blob.is_opaque())
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let Some(clip) = n.clipping_path() else {
                return n.children().into_iter().flatten().any(|c| background(doc, c, frame));
            };
            if !clip.appearance.effects.is_empty() {
                return false;
            }
            if clip.visible {
                let paint = clip.clip_paint();
                // These parts paint behind the clipped members.
                for mut part in [paint.background, paint.fill].into_iter().flatten() {
                    part.set_clipping_path(false);
                    if background(doc, &part, frame) {
                        return true;
                    }
                }
            }
            fills_box(clip, frame) && n.children_over_clipping_path().skip(1).any(|c| background(doc, c, frame))
        }
        _ => false,
    }
}

/// Is the outline of `n`, a path or compound path, one upright rectangle that holds `frame`?
fn fills_box(n: &Node, frame: Rect) -> bool {
    let Some(outline) = vectorcraft_brush::node_bezpath(n) else { return false };
    let elements = outline.elements();
    let mut sides = elements.strip_suffix(&[PathEl::ClosePath]).unwrap_or(elements);
    if let [PathEl::MoveTo(first), .., PathEl::LineTo(last)] = sides
        && first == last
    {
        sides = &sides[..sides.len() - 1];
    }
    let [PathEl::MoveTo(a), PathEl::LineTo(b), PathEl::LineTo(c), PathEl::LineTo(d)] = sides else { return false };
    if !a.is_finite() || !c.is_finite() || a.x == c.x || a.y == c.y {
        return false;
    }
    // The first and third vertices form a diagonal, and the other two fix the order around the box.
    let (ac, ca) = (Point::new(a.x, c.y), Point::new(c.x, a.y));
    ((*b, *d) == (ac, ca) || (*b, *d) == (ca, ac)) && holds(Rect::from_points(*a, *c), frame)
}

/// Does `area` hold `frame`, but for less than a hundredth of a point?
fn holds(area: Rect, frame: Rect) -> bool {
    area.inflate(0.01, 0.01).contains_rect(frame)
}

/// Is `n` a path, a compound path, type or an image?
fn paints_itself(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_))
}

/// Is `n` a path, a compound path or type that has neither paint nor effects?
fn unpainted(n: &Node) -> bool {
    let characters = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => false,
        NodeKind::Text(t) => t.type_path_paint.is_some() || paints_characters(t),
        _ => return false,
    };
    !characters && n.appearance.effects.is_empty() && !n.appearance.items.iter().any(effects::draws)
}

/// Do characters of `t` have a fill or a stroke of their own?
fn paints_characters(t: &TextObject) -> bool {
    t.runs.iter().any(has_paint)
}

/// Do the characters of `run` have a fill or a stroke of their own?
fn has_paint(run: &TextRun) -> bool {
    !run.style.fill.is_none() || run.style.has_stroke()
}

/// Does type `t` of `doc` draw something with the fill or stroke of its characters? Spaces, tabs and line breaks
/// draw only an underline, a strikethrough or a tab leader, and characters that do not fit draw nothing.
pub(super) fn draws_painted_characters(doc: &Document, t: &TextObject) -> bool {
    // Checked first: finding the runs that draw lays out the type.
    paints_characters(t) && vectorcraft_engine_art::type_layout::drawn_runs(doc, t).into_iter().any(|run| t.runs.get(run).is_some_and(has_paint))
}

/// Does type `t` of `doc` have color glyphs whose vector art draws something? They draw in their own colors whether
/// or not their characters have a paint. A glyph that is a bitmap does not count.
pub(super) fn draws_color_art(doc: &Document, t: &TextObject) -> bool {
    vectorcraft_text::laid_out(&doc.inline_resolved(t)).glyphs.iter().any(|g| g.draws_colour_art())
}

fn masked(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

/// Does an object with raster effects `own` draw what is in it directly, not as pixels?
fn draws_directly(own: &[RasterFx]) -> bool {
    !own.iter().any(effects::changes_pixels)
}

/// Does a Rasterize effect among `own` put an opaque white background under the art?
fn white_background(own: &[RasterFx]) -> bool {
    own.iter().any(|fx| matches!(fx, RasterFx::Rasterize(r) if r.white && !r.clipping_mask))
}

/// Is `item` an opaque fill with hard edges?
fn covers(item: &AppearanceItem) -> bool {
    effects::paints(item) && item.is_fill() && !translucent(item) && !soft_edges(&effects::raster_effects(item.effects()))
}
