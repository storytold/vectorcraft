use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use craft_geom::Point;

use super::MAX_INLINE_DEPTH;
use super::exporter::{blend, ctm, in_range, norm, to_path, writable, writable_through, xf};
use super::images::{ImageKey, embed};
use super::nodes::{PaintOverprint, opaque_paint};
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, Color, Cow, Embedding, Exporter, Fill, FillRule, GlyphId, KrillaGlyph, LineCap, LineJoin, ListMarker,
    Mark, Node, NormalizedF32, Paint, Path, Rect, Shape, Size, Stroke, StrokeLayer, Surface, TextLayout, TextObject, krilla, write,
};
use crate::tags::{Shown, Tag, Tagging};
use vectorcraft_doc::text::INLINE_CHAR;
use vectorcraft_doc::{CharStyle, FillLayer, NodeId};
use vectorcraft_effects::{TypePaths, glyphs_overlap, split_run_fills_overlap, type_outline, whole_type_outline};
use vectorcraft_text::{ByRun, PositionedGlyph};

/// Whether a character fill paints with partial opacity.
fn see_through_character_fill(style: &CharStyle) -> bool {
    use vectorcraft_doc::coverage::{draws_color, paint_shows_below};

    let (fill, opacity) = (&style.fill, style.fill_opacity);
    opacity > 0.0 && draws_color(fill) && (opacity < 1.0 || paint_shows_below(fill))
}

/// Whether a see-through fill paints both glyphs and decoration bars.
fn fill_bars_together(style: &CharStyle) -> bool {
    (style.underline || style.strikethrough) && see_through_character_fill(style)
}

/// Whether a see-through fill of `glyphs`, those of one run of `all`, overlaps across PDF text objects or their
/// fallback outlines. A space written after a word ends its text object ([`RunGlyphs::space_after`]).
fn fill_spans_overlap<'g>(
    style: &CharStyle,
    (glyphs, all): (impl Iterator<Item = (usize, &'g PositionedGlyph)>, &RunGlyphs),
    layout: &TextLayout,
    markers: &[Option<&ListMarker>],
    text: &str,
    mut upem: impl FnMut(&PositionedGlyph) -> Option<f64>,
) -> bool {
    if !see_through_character_fill(style) {
        return false;
    }
    let clusters = &all.clusters;
    let mut group: Option<(TextGroup, &PositionedGlyph)> = None;
    let mut index = 0; // Group zero is the single path that fills the fallback outlines.
    let mut marker_chars = None;
    let grouped = glyphs.filter(|(_, g)| !g.off_path).filter_map(|(gi, g)| {
        if clusters.bent(g) || written_unseen(g) {
            return Some((0, g));
        }
        let marker = markers.get(gi).copied().flatten().filter(|_| g.len == 0);
        let source = glyph_source(layout, gi, g, marker, text, &mut marker_chars);
        if draws_nothing(g, source.characters) {
            return None;
        }
        let Some(upem) = (!source.characters.is_empty()).then(|| upem(g)).flatten().filter(|&upem| has_a_text_size(g, upem)) else {
            return Some((0, g));
        };
        let replaced = all.replacement(g, source.hyphen, text).map(|_| g.byte);
        let (next, _) = TextGroup::of(g, upem, marker, source.hyphen, replaced);
        let first = match group {
            Some((first, last)) if first.position(next, clusters, Some(last), g).is_some() => first,
            _ => {
                index += 1;
                next
            }
        };
        group = all.space_after(gi).is_none().then_some((first, g));
        Some((index, g))
    });
    split_run_fills_overlap(grouped)
}

/// Index list markers by glyph for the overlap check.
fn markers_by_glyph(layout: &TextLayout) -> Vec<Option<&ListMarker>> {
    if layout.markers.is_empty() {
        return Vec::new();
    }
    let mut markers = vec![None; layout.glyphs.len()];
    for marker in &layout.markers {
        if let Some(glyphs) = markers.get_mut(marker.glyphs.clone()) {
            glyphs.fill(Some(marker));
        }
    }
    markers
}

impl Exporter<'_> {
    /// Paint character stroke `st` of the glyphs `bp`, drawn as `path`, in the text space `text_xf`
    /// places, with its cap, join and dashes. `bounds` places its unplaced gradients.
    fn character_stroke(&mut self, s: &mut Surface, (bp, path): (&BezPath, &Path), st: &StrokeLayer, page: Rect, bounds: Rect, text_xf: Affine) {
        let overprint = PaintOverprint::character(st.overprint, st.opacity);
        if !self.enlarged_stroke(s, bp, st, page, bounds, overprint, text_xf) {
            self.text_space_stroke(s, (bp, path), st, page, bounds, overprint, text_xf);
        }
    }

    /// The glyphs of `layout`, the type `t`, by run. A tagged paragraph whose characters are read from its
    /// glyphs has the spaces between its words too ([`word_spaces`]). `real`: the type is written as text.
    fn run_glyphs<'l>(&self, layout: &'l TextLayout, t: &TextObject, real: bool) -> RunGlyphs<'l> {
        let mut glyphs = RunGlyphs::new(layout, t.runs.len());
        // The characters of a tagged paragraph are read in the order they are written in.
        if real && matches!(&self.tagging, Tagging::Inside(tag) if tag.written) {
            glyphs.spaces = Some(word_spaces(layout, &glyphs, t));
        }
        glyphs
    }

    /// Paint the type path behind the characters, reporting unsupported stack effects.
    /// Inline graphics ([`vectorcraft_doc::TextRun::inline`]) are drawn as their symbols' art
    /// (vector paths, like symbol instances) where the layout placed them; their characters
    /// write no glyph.
    #[inline(never)]
    pub(super) fn text(&mut self, s: &mut Surface, n: &Node, t: &TextObject, page: Rect) {
        // The type path's own fills and strokes paint behind the characters.
        if let Some(shape) = n.type_path_shape()
            && let vectorcraft_doc::NodeKind::Path { path, rule, .. } = &shape.kind
        {
            self.warn_raster(&shape.appearance.effects, || "path objects".into());
            self.shape(s, &shape, &path.to_bezpath(), *rule, page);
        }
        let doc = self.doc;
        let (resolved, layout) = super::text_layout(doc, t);
        if layout.ruby_omitted {
            self.warn("Ruby readings were omitted to keep text layout bounded");
        }
        let t = &*resolved;
        let source_xf = vectorcraft_doc::placed_document::mounted_source_xf(n, t.xf, self.mounted_origin);
        let tb = t.xf.transform_rect_bbox(layout.bounds);
        // Ruby can't be real text in one run (it isn't characters of the base text): the type's
        // characters go out as outlines where ruby is present, ruby included. Warichu's stacked
        // lines go out as outlines too. A space and the characters a line-break hyphen can stand for
        // follow the plain text.
        let plain = (!self.outline_text && t.ruby.is_empty() && !t.stacks_warichu()).then(|| t.plain_text() + WORD_SPACE + BREAK_HYPHENS);
        let outer = self.start_tag(s, n, t, &layout, plain.is_some());
        // One solid fill under one plain solid stroke, on characters with no paint of their own,
        // is written as the characters' own text, filled then stroked (rendering mode 2), so a
        // PDF editor changes the text that shows (#9311).
        let fill_stroke = plain
            .as_ref()
            .and_then(|_| fill_stroke_text(n, t, &layout, self.tile_placement))
            .filter(|_| layout.glyphs.iter().enumerate().all(|(gi, g)| self.writes_as_text(&layout, gi, g)));
        // Underline and strikethrough bars are painted with that style as paths: filled under the
        // text and stroked over it, so the stroke stays above every fill. So are the outlines of a
        // line real text leaves out (beyond the coordinate limit), filled after the text.
        let mut fill_stroke_rest = BezPath::new();
        let mut fill_stroke_bars = BezPath::new();
        let mut bars_source = None;
        if let Some((fl, ..)) = fill_stroke {
            for (_, bar) in vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), t) {
                fill_stroke_bars.extend(bar.iter());
            }
            bars_source = source_xf.map(|xf| xf * fill_stroke_bars.clone());
            fill_stroke_bars.apply_affine(t.xf);
            self.outline_items(s, &[AppearanceItem::Fill(fl.clone())], (&fill_stroke_bars, bars_source.as_ref()), page, tb);
        }
        // The object's own fills and strokes paint the whole outline: those below the Characters
        // row under the characters, the others over them.
        let (below, above) = n.appearance.split_contents();
        let all = (!n.appearance.items.is_empty() && fill_stroke.is_none()).then(|| {
            let bars = vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), t);
            let mut all = whole_type_outline(&layout, &bars, &n.appearance.items);
            let source = source_xf.map(|xf| xf * all.stroke());
            all.apply_affine(t.xf);
            (all, source)
        });
        // Brush art can paint any distance from its stroke.
        let brushes = if vectorcraft_brush::reach(&self.symbols, n) > 0.0 { f64::INFINITY } else { 0.0 };
        if let Some((all, source)) = &all {
            self.own_items(s, below, (all, source.as_ref(), brushes), page, tb);
        }
        // A see-through solid fill of the object's own right over characters without paint is
        // written as the characters' fill, in a group with its opacity: as text, not as outlines
        // with an invisible copy. The outlines real text leaves are filled in the same group, on the
        // page: their coordinates can be beyond the limit in the type's own space.
        let mut faded_rest = BezPath::new();
        let faded = if plain.is_some() && fill_stroke.is_none() { see_through_fill(n, t, &layout) } else { None };
        let filled = faded.map(|fl| filled_with(t, &fl.paint));
        let t = filled.as_ref().unwrap_or(t);
        let above = if faded.is_some() { above.get(1..).unwrap_or_default() } else { above };
        if let Some(fl) = faded {
            let overprints = self.overprints_on(s, BlendMode::Normal);
            self.push_paint_opacity(s, page, fl.opacity, overprints);
        }
        // Real text: the characters' fills as text in embedded fonts. The type's transform is
        // pushed for each fill and stroke of the characters, inside its form when the fill or
        // stroke overprints.
        let text_space = xf(t.xf);
        // The page in text space, where color glyphs' art is drawn; none when the transform
        // flattens the type.
        let text_page = (t.xf.determinant().abs() > 0.0).then(|| t.xf.inverse().transform_rect_bbox(page));
        let bars = vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), t);
        let glyphs = self.run_glyphs(&layout, t, plain.is_some());
        let ruby = ByRun::new(&layout.ruby, t.runs.len(), |g| g.run);
        let bars = ByRun::new(&bars, t.runs.len(), |(run, _)| *run);
        // The characters' tiles, strokes and color glyphs' art are placed in text space.
        let placement = self.tile_placement;
        self.tile_placement = placement * t.xf;
        // What the page shows of the type, in text space: no point of it when it is flattened, or drawn
        // through a clear fill of its own.
        let nowhere = Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let clear = faded.is_some_and(|fl| fl.opacity <= 0.0);
        let shown = Some(text_page.filter(|_| !clear).unwrap_or(nowhere));
        let typed = plain.as_deref().map_or_else(|| Cow::Owned(t.plain_text()), Cow::Borrowed);
        let markers = markers_by_glyph(&layout);
        for (i, run) in t.runs.iter().enumerate() {
            let stroked = run.style.has_stroke();
            let mut outlined = TypePaths::default();
            for (_, g) in glyphs.of(i).chain(ruby.of(i)) {
                outlined.push(&g.outline, stroked);
            }
            // Underline and strikethrough bars are paths, with real text too (#847).
            let mut run_bars = BezPath::new();
            for (_, (_, bar)) in bars.of(i) {
                run_bars.extend(bar.iter());
                outlined.push(bar, stroked);
            }
            if let (Some((fl, st, width)), Some(text)) = (fill_stroke, plain.as_deref()) {
                s.push_transform(&text_space);
                let (left, _) = self.glyph_text(s, &layout, &glyphs, i, text, (&fl.paint, 1.0), Some((st, width)), shown, None, true);
                s.pop();
                fill_stroke_rest.extend(left.iter());
                continue;
            }
            let (fill, opacity) = (&run.style.fill, run.style.fill_opacity);
            // Colour bitmap glyphs (emoji) real text doesn't write: all of them, or those it leaves.
            let mut images: Option<Vec<usize>> = None;
            let mut as_outlines = false;
            // Color glyphs that darken are below the letters of their run, as on the canvas.
            if run.style.outlines_darken {
                self.color_glyphs(s, run, glyphs.of(i).map(|(_, g)| g), &text_space, text_page, shown);
            }
            let overprint = PaintOverprint::character(run.style.overprint_fill, opacity);
            overprint.draw_non_contour(self, s, fill, (opacity, BlendMode::Normal), |ex, s| {
                s.push_transform(&text_space);
                let page = text_page.unwrap_or(page);
                as_outlines = ex.fills_outlines(&run.style, (&glyphs, i), &layout, &markers, plain.as_deref());
                ex.without_ink(
                    s,
                    fill,
                    |ex, ms, g| ex.fade(ms, g, layout.bounds, outlined.fill().bounding_box(), true, page),
                    |ex, s, fill| {
                        // The outlines left to fill as paths: all of them, or those real text leaves.
                        let outlines = match plain.as_deref().filter(|_| !fill.is_none() && !as_outlines) {
                            Some(text) => {
                                let (mut left, unwritten) =
                                    ex.glyph_text(s, &layout, &glyphs, i, text, (fill, opacity), None, shown, Some(false), faded.is_some());
                                images = Some(unwritten);
                                left.extend(run_bars.iter());
                                if faded.is_some() {
                                    faded_rest.extend(left.iter());
                                    left = BezPath::new();
                                }
                                Cow::Owned(left)
                            }
                            None if fill.is_none() => Cow::Borrowed(outlined.fill()),
                            None => Cow::Borrowed(outlined.fill_with_stroke()),
                        };
                        let style = (opacity, BlendMode::Normal, overprint);
                        let rule = krilla::paint::FillRule::NonZero;
                        let shown = shown.filter(|_| ex.paint_shows(fill, opacity));
                        if let Some(path) = ex.art_path(s, &outlines, 0.0, shown)
                            && !ex.area(s, (&path, &outlines), rule, fill, style, layout.bounds, outlines.bounding_box(), true, page)
                        {
                            if let Some(paint) = ex.paint(s, fill, layout.bounds) {
                                ex.fill_path(s, (&outlines, &path), Fill { paint, opacity: norm(opacity), rule }, opaque_paint(fill), page);
                            } else {
                                ex.paint_past_limits(s, fill, outlines.bounding_box(), shown);
                            }
                        }
                    },
                );
                s.pop();
            });
            // Type drawn as outlines alone doesn't reach the text writer, which warns of the glyphs whose
            // colors are left out.
            if plain.is_none() || (fill.is_none() && stroked) {
                self.warn_of_unused_colors_in(&layout, glyphs.of(i), &typed);
            }
            if !run.style.outlines_darken {
                let images = images.unwrap_or_else(|| glyphs.of(i).map(|(gi, _)| gi).collect());
                self.color_glyphs(s, run, images.iter().filter_map(|&gi| layout.glyphs.get(gi)), &text_space, text_page, shown);
            }
            // Characters with neither fill nor stroke (a scanned page's recognized text), or whose
            // fill is drawn as art ([`Self::fills_outlines`]: a dithered gradient's image, a pattern),
            // are still text: written invisible (rendering mode 3), so they can still be selected
            // and searched.
            let unpainted = fill.is_none() && !run.style.has_stroke();
            if let Some(text) = plain.as_deref().filter(|_| unpainted || as_outlines) {
                self.invisible = true;
                crate::forms::form(s, Mark::Invisible, |s| {
                    s.push_transform(&text_space);
                    // The paint only lets the writer write the text; the glyphs it can't write
                    // as text draw nothing, and colour bitmap glyphs are drawn already.
                    self.glyph_text(s, &layout, &glyphs, i, text, (&Paint::solid(Color::gray(0.0)), 1.0), None, None, None, false);
                    s.pop();
                });
            } else if let Some(text) = plain.as_deref().filter(|_| glyphs.of(i).any(|(_, g)| written_unseen(g))) {
                // Glyphs bent along a path were drawn as their outlines (text is set straight), and
                // those that show another glyph's picture as images: they are written again as
                // invisible text, straight where they stand, so they can still be selected,
                // searched and copied.
                self.invisible = true;
                crate::forms::form(s, Mark::Invisible, |s| {
                    s.push_transform(&text_space);
                    self.glyph_text(s, &layout, &glyphs, i, text, (&Paint::solid(Color::gray(0.0)), 1.0), None, None, Some(true), false);
                    s.pop();
                });
            }
            if run.style.has_stroke() {
                let st = run.style.stroke_layer();
                s.push_transform(&text_space);
                let path = self.art_path(s, outlined.stroke(), st.reach(), shown.filter(|_| self.paint_shows(&st.paint, st.opacity)));
                s.pop();
                if let Some(path) = path {
                    self.character_stroke(s, (outlined.stroke(), &path), &st, page, layout.bounds, t.xf);
                }
            }
        }
        self.tile_placement = placement;
        if let Some(fl) = faded {
            faded_rest.apply_affine(t.xf);
            self.fill_opaque(s, fl, &faded_rest, page, tb);
            s.pop();
        }
        if let Some((fl, st, _)) = fill_stroke {
            let mut rest_source = source_xf.map(|xf| xf * fill_stroke_rest.clone());
            fill_stroke_rest.apply_affine(t.xf);
            self.outline_items(s, &[AppearanceItem::Fill(fl.clone())], (&fill_stroke_rest, rest_source.as_ref()), page, tb);
            fill_stroke_rest.extend(fill_stroke_bars.iter());
            if let (Some(rest), Some(bars)) = (rest_source.as_mut(), bars_source.as_ref()) {
                rest.extend(bars.iter());
            }
            self.outline_items(s, &[AppearanceItem::Stroke(st.clone())], (&fill_stroke_rest, rest_source.as_ref()), page, tb);
        }
        s.set_fill(None);
        s.set_stroke(None);
        if self.inline_depth < MAX_INLINE_DEPTH {
            self.inline_depth += 1;
            for ig in &layout.inlines {
                let Some((run, art)) = t.runs.get(ig.run).and_then(|r| Some((r, r.inline.as_ref()?))) else { continue };
                let Some(sym) = self.symbols.symbol(&art.symbol) else { continue };
                let mut node = (*sym.art).clone();
                darken_picture(run, &mut node);
                // Strokes scale with the art, as on the canvas.
                doc.inline_placement(&art.symbol, source_xf.unwrap_or(t.xf) * ig.xf).place(&mut node);
                if source_xf.is_some() {
                    vectorcraft_doc::placed_document::rebase_mounted_art(&mut node, self.mounted_origin);
                } else {
                    vectorcraft_doc::placed_document::rebase_materialized_art(&mut node, self.mounted_origin);
                }
                self.node(s, &node, page, true);
                if let Tagging::Inside(shown) = &mut self.tagging {
                    let text = shown.nested.drain(..).map(|(_, text)| text).collect::<Vec<_>>().join(" ");
                    shown.inline.push((ig.byte, text));
                }
            }
            self.inline_depth -= 1;
        }
        if let Some((all, source)) = &all {
            self.own_items(s, above, (all, source.as_ref(), brushes), page, tb);
        }
        if let Some(outer) = outer {
            self.end_tag(s, outer, n.id, t, &layout);
        }
    }

    /// Draws the color glyphs among `glyphs` of `run`, which paint themselves, whatever the fill. `text_space`
    /// places the type on the page, which is `text_page` in the type's space: none when that is flattened. What
    /// the page shows of the type is `shown`.
    fn color_glyphs<'g>(
        &mut self,
        s: &mut Surface,
        run: &vectorcraft_doc::TextRun,
        glyphs: impl Iterator<Item = &'g PositionedGlyph>,
        text_space: &krilla::geom::Transform,
        text_page: Option<Rect>,
        shown: Option<Rect>,
    ) {
        s.push_transform(text_space);
        for g in glyphs {
            self.glyph_image(s, g, run.style.outlines_darken, shown);
            // COLR and SVG glyphs: their layers, as art.
            if let Some(text_page) = text_page
                && let Some(mut art) = g.placed_colour(Affine::IDENTITY)
            {
                darken_picture(run, &mut art);
                let art_page = self.glyph_page(s, &art, text_page);
                let tagging = std::mem::take(&mut self.tagging);
                self.node(s, &art, art_page, true);
                self.tagging = tagging;
            }
        }
        s.pop();
    }

    /// Whether the fill of run `run` in `style` fills the outlines of its characters (`glyphs`: the glyphs by
    /// run), over which they are written as invisible text: an area paint ([`Self::area_paint`]), a see-through
    /// fill on characters with bars, with color glyphs or that meet across text objects ([`fill_spans_overlap`]),
    /// or in a run with color glyphs a gradient without ink drawn through a soft mask ([`Self::without_ink`]) and
    /// any fill where those glyphs darken as pictures ([`CharStyle::outlines_darken`]).
    /// Color glyphs paint themselves, whatever the fill, so they are drawn on their own and not as text with that
    /// opacity, in that mask or without that blend mode: before the outlines where they darken, and after them
    /// elsewhere.
    /// [`Self::may_fill_outlines`] is the part of this that does not depend on the art around the type.
    fn fills_outlines(
        &mut self,
        style: &CharStyle,
        (glyphs, run): (&RunGlyphs, usize),
        layout: &TextLayout,
        markers: &[Option<&ListMarker>],
        text: Option<&str>,
    ) -> bool {
        let fill = &style.fill;
        if self.area_paint(fill, true) {
            return true;
        }
        let colored = glyphs.of(run).any(|(_, g)| paints_itself(g));
        let joined = fill_bars_together(style)
            || text.is_some_and(|text| {
                fill_spans_overlap(style, (glyphs.of(run), glyphs), layout, markers, text, |g| {
                    looks_as_laid_out(g).then(|| self.font(g.font_id)).flatten().map(|(_, upem)| upem)
                })
            });
        if !self.may_fill_outlines(style, colored, joined) {
            return false;
        }
        if !joined
            && style.fill_opacity >= 1.0
            && !style.outlines_darken
            && !matches!(fill, Paint::Gradient(g) if self.inkless_blend(g) == Some(true))
        {
            return false;
        }
        // Invisible text skips color glyphs.
        if colored {
            self.spell_out();
        }
        true
    }

    /// Whether [`Self::fills_outlines`] can be true for a run in `style`, with color glyphs or not
    /// (`colored`) and with a see-through fill that bars or meeting characters paint twice or not
    /// (`joined`), whatever the overprint and blend mode it is drawn in.
    fn may_fill_outlines(&self, style: &CharStyle, colored: bool, joined: bool) -> bool {
        let (fill, opacity) = (&style.fill, style.fill_opacity);
        let masks = colored && self.holds_groups() && self.file_images_keep_inks();
        self.area_paint(fill, true)
            || joined
            || (colored && (opacity < 1.0 || style.outlines_darken) && !fill.is_none())
            || (masks && matches!(fill, Paint::Gradient(g) if self.gradient_without_ink(g) == Some(true)))
    }

    /// Start the type object `n` (`t` laid out as `layout`) in the structure tree, for
    /// [`Self::end_tag`] to end → [`Exporter::tagging`] as it was. `None` with that off, or where
    /// the type can't be marked. `real`: its characters are written as text where their fonts
    /// allow it.
    fn start_tag(&mut self, s: &mut Surface, n: &Node, t: &TextObject, layout: &TextLayout, real: bool) -> Option<Tagging> {
        // The index of the tag this pass uses again, if any.
        let again = match self.tagging {
            Tagging::Off => return None,
            Tagging::Again(index) => Some(index),
            Tagging::Reserved(ref tags) | Tagging::AgainFrom(ref tags) => tags.get(&n.id).copied(),
            Tagging::Inside(ref shown) if shown.skip_nested.contains(&n.id) => return Some(std::mem::take(&mut self.tagging)),
            Tagging::On | Tagging::Inside(_) => None,
        };
        let mut tag = None;
        if !matches!(self.tagging, Tagging::Inside(_)) {
            tag = again.or_else(|| u32::try_from(self.tags.len()).ok());
            if !tag.is_some_and(|index| crate::tags::mark(s, false, index)) {
                self.warn("some text couldn't be tagged and is left out of the structure tree");
                return None;
            }
            if let Some(index) = tag.filter(|_| again.is_none()) {
                self.linked.add_text(index);
                self.tags.push(Tag { node: n.id, actual: None });
            }
        }
        // Characters with a stroke alone are drawn as their stroked outlines.
        let written = real
            && glyphs_in_reading_order(layout, t.runs.len())
            && t.runs.iter().all(|r| !r.style.fill.is_none() || !r.style.has_stroke())
            && layout.glyphs.iter().enumerate().all(|(gi, g)| {
                // Kashidas stand for no characters.
                if g.off_path || (g.len == 0 && layout.marker_of(gi).is_none() && break_hyphen(g).is_none()) {
                    return true;
                }
                if g.image.is_some() || g.colour.is_some() {
                    // Invisible text skips color glyphs.
                    t.runs.get(g.run).is_some_and(|r| !r.style.fill.is_none() && !self.area_paint(&r.style.fill, true))
                } else {
                    self.writes_as_text(layout, gi, g)
                }
            });
        Some(std::mem::replace(&mut self.tagging, Tagging::Inside(Shown { tag, written, ..Default::default() })))
    }

    /// End the type object that [`Self::start_tag`] started, `outer` being what it returned. When
    /// its characters aren't all written as text in character order, are bent along a path, show
    /// another glyph's picture, or stand in an inline graphic, its element spells them all out ([`shown_text`]).
    fn end_tag(&mut self, s: &mut Surface, outer: Tagging, id: NodeId, t: &TextObject, layout: &TextLayout) {
        let Tagging::Inside(shown) = std::mem::replace(&mut self.tagging, outer) else { return };
        match &mut self.tagging {
            Tagging::Off => {}
            Tagging::On | Tagging::Reserved(_) | Tagging::Again(_) | Tagging::AgainFrom(_) => {
                if let Some(index) = shown.tag {
                    // A second pass can write the same characters again.
                    if (!shown.written || matches!(self.tagging, Tagging::Again(_) | Tagging::AgainFrom(_)))
                        && let Some(tag) = self.tags.get_mut(index as usize)
                    {
                        tag.actual = Some(shown_text(&t.plain_text(), layout, shown.inline));
                    }
                    // A missing end mark makes tags::finish reject the unpaired mark.
                    crate::tags::mark(s, true, index);
                }
            }
            Tagging::Inside(around) => {
                let characters = shown_text(&t.plain_text(), layout, shown.inline);
                if characters.is_empty() {
                    return;
                }
                // Inline graphics are drawn after the text around them, out of its reading order.
                around.written = false;
                around.nested.push((id, characters));
            }
        }
    }

    /// Fill a type object's glyph outlines `bp` with its own fill `fl` at full opacity, in a group
    /// that has the fill's (`tb`: the type's bounds).
    fn fill_opaque(&mut self, s: &mut Surface, fl: &FillLayer, bp: &BezPath, page: Rect, tb: Rect) {
        let Some(path) = self.art_path(s, bp, 0.0, self.paint_shows(&fl.paint, fl.opacity).then_some(page)) else { return };
        let opaque = AppearanceItem::Fill(FillLayer { opacity: 1.0, ..fl.clone() });
        self.text_items(s, &[opaque], (bp, None), &path, page, tb);
    }

    /// [`Self::text_items`] on outlines `bp` that have no path yet. Those that can't be written are
    /// noted ([`Self::items_past_limits`]).
    fn outline_items(&mut self, s: &mut Surface, items: &[AppearanceItem], (bp, source): (&BezPath, Option<&BezPath>), page: Rect, tb: Rect) {
        match to_path(s, bp) {
            Some(path) => self.text_items(s, items, (bp, source), &path, page, tb),
            None => self.items_past_limits(s, items, bp, 0.0, page),
        }
    }

    /// Note outlines `bp`, which `s` can't hold, where one of the fills and strokes `items` would
    /// show on `page` ([`Self::outline_past_limits`]). `brushes`: how far past the strokes their brush
    /// art paints.
    #[inline(never)]
    fn items_past_limits<'i>(&mut self, s: &Surface, items: impl IntoIterator<Item = &'i AppearanceItem>, bp: &BezPath, brushes: f64, page: Rect) {
        let reach = |item: &AppearanceItem| match item {
            AppearanceItem::Fill(fl) => fl.paint.contour_outset(),
            AppearanceItem::Stroke(st) => st.reach() + if st.brush.is_some() { brushes } else { 0.0 },
        };
        if let Some(reach) = items.into_iter().filter(|i| self.item_shows(i)).map(reach).reduce(f64::max) {
            self.outline_past_limits(s, bp, reach, Some(page));
        }
    }

    /// Some of a type object's own fills and strokes (`items`) on the outline `all` of the whole type
    /// (`tb`: its bounds). `source` is the path of its strokes before a mounted document moved it.
    /// Outlines that can't be written are noted ([`Self::items_past_limits`], which takes `brushes`).
    fn own_items(
        &mut self,
        s: &mut Surface,
        items: &[AppearanceItem],
        (all, source, brushes): (&TypePaths, Option<&BezPath>, f64),
        page: Rect,
        tb: Rect,
    ) {
        if items.is_empty() {
            return;
        }
        for (bp, items) in all.rows(items) {
            match to_path(s, bp) {
                Some(path) => self.text_items(s, items, (bp, source), &path, page, tb),
                None => self.items_past_limits(s, items, bp, brushes, page),
            }
        }
    }

    /// Some of a type object's own fills and strokes (`items`) on its glyph outlines `bp` (`path`;
    /// `tb`: their bounds). Strokes take every stroke option, as on paths, and one without a paint
    /// draws nothing, not even its brush art.
    #[allow(clippy::too_many_arguments)]
    fn text_items(
        &mut self,
        s: &mut Surface,
        items: &[AppearanceItem],
        (bp, source): (&BezPath, Option<&BezPath>),
        path: &Path,
        page: Rect,
        tb: Rect,
    ) {
        for item in items {
            match item {
                AppearanceItem::Fill(fl) if fl.visible => {
                    let overprint = PaintOverprint::object(fl.overprint, fl.opacity);
                    overprint.draw_non_contour(self, s, &fl.paint, (fl.opacity, fl.blend), |ex, s| {
                        ex.without_ink(
                            s,
                            &fl.paint,
                            |ex, ms, g| ex.fade(ms, g, tb, bp.bounding_box(), true, page),
                            |ex, s, own| {
                                let style = (fl.opacity, fl.blend, overprint);
                                let rule = krilla::paint::FillRule::NonZero;
                                if ex.area(s, (path, bp), rule, own, style, tb, bp.bounding_box(), true, page) {
                                    return;
                                }
                                let Some(paint) = ex.paint(s, own, tb) else {
                                    ex.paint_past_limits(s, own, bp.bounding_box(), (fl.opacity > 0.0).then_some(page));
                                    return;
                                };
                                let bl = fl.blend != BlendMode::Normal;
                                if bl {
                                    s.push_blend_mode(blend(fl.blend));
                                }
                                ex.fill_path(s, (bp, path), Fill { paint, opacity: norm(fl.opacity), rule }, opaque_paint(own), page);
                                if bl {
                                    s.pop();
                                }
                            },
                        );
                    });
                }
                AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0 => {
                    let overprint = PaintOverprint::object(st.overprint, st.opacity);
                    self.stroke(s, (bp, source), path, FillRule::NonZero, st, page, tb, overprint, None);
                }
                _ => {}
            }
        }
        s.set_fill(None);
        s.set_stroke(None);
    }

    /// Fill the glyphs of run `run` of `layout` (`glyphs`: all of its glyphs by run) with `fill` at `opacity` as
    /// text in their fonts, embedded (in text space; `text` is the plain text followed by
    /// [`WORD_SPACE`] and [`BREAK_HYPHENS`], the characters the glyphs stand for, which make the text
    /// selectable and searchable) → the outlines of the glyphs left to draw as paths:
    /// those of fonts that can't be embedded, missing glyphs, and glyphs whose font would draw them
    /// in colours the layout leaves out ([`looks_as_laid_out`]). Glyphs sharing a font, a frame
    /// (size, scale, rotation) and a layout line are written together. Colour glyphs (bitmap emoji,
    /// COLR, SVG), where `shown` is given, are written as text too, which draws their images or layers; the
    /// indices of those it can't write or draw (SVG glyphs, and bitmaps that are another glyph's
    /// picture) are returned with the outlines. The
    /// hyphen the layout adds where it breaks a line inside a word ([`break_hyphen`]) is written
    /// as the character its glyph stands for, on its own after the glyphs before it. The glyphs of
    /// a list marker are written as the marker's characters ([`marker_chars`]), apart from the
    /// plain text's glyphs; a marker glyph that stands for none of them is drawn as a path.
    ///
    /// In a tagged paragraph ([`RunGlyphs::spaces`]) a space follows each word that only the layout sets
    /// apart from the next one, and the hyphen the layout adds is read as a soft hyphen (ISO 32000-1,
    /// 14.8.2.2.3 and 14.8.2.5). A space that the font can't write leaves the characters to the
    /// element's `/ActualText`.
    ///
    /// `shown`: what the page shows, in text space, for text that is seen: its colour glyphs are
    /// written too, and lines past the coordinates a file holds are noted
    /// ([`Self::glyphs_past_limits`]). `None` for invisible text.
    ///
    /// `stroke`: the stroke the glyphs are also written with, and its width in text space (the
    /// text is then filled, then stroked).
    ///
    /// The parts of a cluster that can't be written together, turned by different angles along a
    /// path, share one replacement text ([`ClusterParts`]), so that the cluster is read once.
    ///
    /// `bent`: `Some(false)` writes the glyphs bent along a path ([`vectorcraft_text::GlyphBend`]),
    /// and the run's others of their clusters, as outlines, not text (text is set straight), and
    /// leaves those that show another glyph's picture to be drawn; `Some(true)` writes only those
    /// ([`written_unseen`]), as text where they stand straight; `None` writes all of them as text.
    /// With any `bent`, a pass without `shown` leaves out glyphs the font itself paints, except those
    /// that show another glyph's picture.
    ///
    /// `stands_in`: the text stands in for the object's own paint, drawn as outlines otherwise: a
    /// line it leaves out ([`Self::draw_glyph_line`]) comes back as its glyphs' outlines too.
    #[allow(clippy::too_many_arguments)]
    fn glyph_text(
        &mut self,
        s: &mut Surface,
        layout: &TextLayout,
        glyphs: &RunGlyphs,
        run: usize,
        text: &str,
        (fill, opacity): (&Paint, f32),
        stroke: Option<(&StrokeLayer, f64)>,
        shown: Option<Rect>,
        bent: Option<bool>,
        stands_in: bool,
    ) -> (BezPath, Vec<usize>) {
        let (mut rest, mut unwritten) = (BezPath::new(), vec![]);
        let mut line: Option<GlyphLine> = None;
        // The text a line's glyphs stand for: `text`, or its list marker's characters.
        let text_of = |l: &GlyphLine| l.group.marker.and_then(|m| layout.marker_of(m)).map_or(text, |m| m.text.as_str());
        // The characters of the list marker being written that each of its glyphs stands for.
        let mut marker = None;
        // The glyphs of `line`, for a line left out of text that stands in for outlines.
        let mut in_line: Vec<usize> = vec![];
        let left_out = |ex: &mut Self, s: &Surface, rest: &mut BezPath, (drawn, written): (bool, bool), glyphs: &mut Vec<usize>| {
            if !written {
                ex.spell_out();
            }
            let line = glyphs.iter().filter_map(|&gi| layout.glyphs.get(gi));
            if !drawn && stands_in {
                for g in line {
                    rest.extend(type_outline(&g.outline, stroke.is_some()).iter());
                }
            } else if !written {
                ex.glyphs_past_limits(s, line, (fill, opacity), shown);
            }
            glyphs.clear();
        };
        // Write `line`, if there is one.
        let flush = |ex: &mut Self,
                     s: &mut Surface,
                     line: &mut Option<GlyphLine>,
                     rest: &mut BezPath,
                     in_line: &mut Vec<usize>,
                     replacing: &mut Replacement<'_>| {
            if let Some(l) = line.take() {
                let text = text_of(&l);
                let drawn = ex.draw_glyph_line(s, l, text, (fill, opacity, layout.bounds), stroke, replacing);
                if drawn.1 {
                    in_line.iter().filter_map(|&gi| layout.glyphs.get(gi)).for_each(|g| glyphs.clusters.written(g));
                }
                left_out(ex, s, rest, drawn, in_line);
            }
        };
        let mut replacing = Replacement::default();
        for (gi, g) in glyphs.of(run) {
            let coloured = g.image.is_some() || g.colour.is_some();
            // Invisible text leaves out the glyphs that would show in it (their font's own glyphs
            // hold their colours).
            if coloured && shown.is_none() && !shows_other_glyph(g) {
                continue;
            }
            match (bent, glyphs.clusters.bent(g) || written_unseen(g)) {
                (Some(false), true) => {
                    // The invisible text pass handles these glyphs.
                    rest.extend(g.outline.iter());
                    if coloured {
                        unwritten.push(gi);
                    }
                    continue;
                }
                (Some(true), false) => continue,
                _ => {}
            }
            let in_marker = (g.len == 0).then(|| layout.marker_of(gi)).flatten();
            let source = glyph_source(layout, gi, g, in_marker, text, &mut marker);
            // Characters before the start of an open path are not drawn, spaces included.
            if g.off_path || draws_nothing(g, source.characters) {
                continue;
            }
            let font = (!source.characters.is_empty()).then(|| self.text_font(g)).flatten();
            let Some((font, upem)) = font.filter(|(_, upem)| has_a_text_size(g, *upem)) else {
                rest.extend(g.outline.iter());
                if coloured {
                    unwritten.push(gi);
                }
                // Kashidas stand for no characters.
                if !source.characters.is_empty() || in_marker.is_some() {
                    self.spell_out();
                }
                continue;
            };
            // SVG glyphs are written as text that draws nothing (see the serialize settings): their
            // art is drawn, or else their outline.
            if is_svg_glyph(g) {
                if coloured {
                    unwritten.push(gi);
                } else {
                    rest.extend(g.outline.iter());
                }
            }
            let space = glyphs.space_after(gi).map(|at| (font.clone(), at));
            let replacement = glyphs.replacement(g, source.hyphen, text);
            if source.hyphen || replacement.map(|_| g.byte) != replacing.of {
                flush(self, s, &mut line, &mut rest, &mut in_line, &mut replacing);
                replacing.next(s, replacement.map(|r| (g.byte, r)));
            }
            let (group, advance) = TextGroup::of(g, upem, in_marker, source.hyphen, replacing.of);
            let last = in_line.last().and_then(|&i| layout.glyphs.get(i));
            let position = line.as_ref().and_then(|l| l.group.position(group, &glyphs.clusters, last, g));
            let position = match position {
                Some(position) => position,
                None => {
                    flush(self, s, &mut line, &mut rest, &mut in_line, &mut replacing);
                    line = Some(GlyphLine { font, group, glyphs: vec![] });
                    Point::ORIGIN
                }
            };
            if let Some(l) = line.as_mut() {
                // The first written glyph carries the cluster's range.
                let range = if replacing.of.is_some() && (!in_line.is_empty() || replacing.pending.is_none_or(str::is_empty)) {
                    g.byte..g.byte
                } else {
                    source.range
                };
                l.glyphs.push((g.gid, position, advance, range));
                in_line.push(gi);
            }
            // A line-break hyphen is written on its own, and so is the space after a word.
            if source.hyphen || space.is_some() {
                flush(self, s, &mut line, &mut rest, &mut in_line, &mut replacing);
                replacing.next(s, None);
            }
            if let Some((font, at)) = space {
                line = word_space(font, g, upem, at, text);
                if line.is_none() {
                    self.spell_out();
                }
                flush(self, s, &mut line, &mut rest, &mut in_line, &mut replacing);
            }
        }
        flush(self, s, &mut line, &mut rest, &mut in_line, &mut replacing);
        replacing.next(s, None);
        (rest, unwritten)
    }

    /// Have the element of the tagged type being written spell its characters out ([`Self::end_tag`]).
    fn spell_out(&mut self) {
        if let Tagging::Inside(tag) = &mut self.tagging {
            tag.written = false;
        }
    }

    /// Note the glyphs of a line filled with `fill` at `opacity` that [`Self::draw_glyph_line`] left out
    /// ([`Self::past_limits`]): their outlines where the fill shows, and colour glyphs whatever it is.
    /// SVG glyphs are drawn apart from the text.
    #[inline(never)]
    fn glyphs_past_limits<'g>(
        &mut self,
        s: &Surface,
        glyphs: impl Iterator<Item = &'g PositionedGlyph>,
        (fill, opacity): (&Paint, f32),
        shown: Option<Rect>,
    ) {
        if self.image_left_out.is_none() {
            return;
        }
        for g in glyphs.filter(|g| !is_svg_glyph(g)) {
            let image = g.placed_image().map(|(image, to_text)| to_text.transform_rect_bbox(image.rect()));
            let art = g.colour.as_ref().and_then(|art| art.geometric_bounds()).map(|b| g.xf.transform_rect_bbox(b));
            let outline = (!g.outline.elements().is_empty() && self.paint_shows(fill, opacity)).then(|| g.outline.control_box());
            for ink in [image, art, outline].into_iter().flatten() {
                self.past_limits(s, ink, shown);
            }
        }
    }

    /// Draw colour bitmap glyph `g`'s image (on `s` in text space), its PNG written once, with Darken where
    /// it `darkens`. One past the coordinates a file holds is noted where `shown` shows it ([`Self::past_limits`]).
    fn glyph_image(&mut self, s: &mut Surface, g: &vectorcraft_text::PositionedGlyph, darkens: bool, shown: Option<Rect>) {
        let Some((image, to_text)) = g.placed_image() else { return };
        if !writable(s, to_text, image.rect()) {
            self.past_limits(s, to_text.transform_rect_bbox(image.rect()), shown);
            return;
        }
        let cache = ImageKey::glyph(image.blob.content_key());
        let img = match self.images.get(&cache) {
            Some(img) => img.clone(),
            None => {
                let img = embed(&image.blob, self.interpolate, self.sixteen_bit, self.out.source_profiles());
                self.images.insert(cache, img.clone());
                img
            }
        };
        let (Some(img), Some(size)) = (img, Size::from_wh(image.width as f32, image.height as f32)) else { return };
        s.push_transform(&xf(to_text));
        if darkens {
            s.push_blend_mode(krilla::blend::BlendMode::Darken);
        }
        s.draw_image(img, size);
        if darkens {
            s.pop();
        }
        s.pop();
    }

    /// Draw glyphs `line` (of `text`), filled with `fill` at `opacity` (its space is text space, where
    /// `bounds` is), then stroked with `stroke` at its width in text space. A line that would be
    /// written with a pen position, size or spacing (in thousandths of an em) beyond [`MAX_COORD`]
    /// is left out → `false`. The second result says whether the line was written as text; only then
    /// is the replacement text `replacing` started around it.
    fn draw_glyph_line(
        &mut self,
        s: &mut Surface,
        line: GlyphLine,
        text: &str,
        (fill, opacity, bounds): (&Paint, f32, Rect),
        stroke: Option<(&StrokeLayer, f64)>,
        replacing: &mut Replacement<'_>,
    ) -> (bool, bool) {
        let TextGroup { size, frame, .. } = line.group;
        let glyphs: Vec<KrillaGlyph> = line
            .glyphs
            .iter()
            .enumerate()
            .map(|(i, (gid, position, advance, range))| {
                let next = line.glyphs.get(i + 1).map_or(position.x + advance, |n| n.1.x);
                // Horizontal placement is already in the advances; krilla offsets use y up.
                KrillaGlyph::new(GlyphId::new(*gid), ((next - position.x) / size) as f32, 0.0, (-position.y / size) as f32, 0.0, range.clone(), None)
            })
            .collect();
        let pens: Vec<(Point, f64)> = line.glyphs.iter().map(|(_, position, advance, _)| (*position, *advance)).collect();
        if !line_fits(ctm(s) * frame, size, &pens) {
            return (false, false);
        }
        s.push_transform(&xf(frame));
        let paint = self.paint_in(s, fill, bounds, frame.inverse());
        let written = paint.is_some();
        if let Some(paint) = paint {
            // The replacement goes around the line's transform, as it can hold several lines.
            s.pop();
            replacing.start(s);
            s.push_transform(&xf(frame));
            // The line's frame keeps text space's scale (see `fill_stroke_text`): the width is
            // the same in both.
            let stroke = stroke.and_then(|(st, width)| {
                let paint = self.paint_in(s, &st.paint, bounds, frame.inverse())?;
                Some(Stroke {
                    paint,
                    width: width as f32,
                    miter_limit: st.miter_limit.max(1.0) as f32,
                    line_cap: match st.cap {
                        LineCap::Butt => krilla::paint::LineCap::Butt,
                        LineCap::Round => krilla::paint::LineCap::Round,
                        LineCap::Square => krilla::paint::LineCap::Square,
                    },
                    line_join: match st.join {
                        LineJoin::Miter => krilla::paint::LineJoin::Miter,
                        LineJoin::Round => krilla::paint::LineJoin::Round,
                        LineJoin::Bevel => krilla::paint::LineJoin::Bevel,
                    },
                    opacity: NormalizedF32::ONE,
                    dash: None,
                })
            });
            s.set_stroke(stroke);
            s.set_fill(Some(Fill { paint, opacity: norm(opacity), rule: krilla::paint::FillRule::NonZero }));
            s.draw_glyphs(krilla::geom::Point::from_xy(0.0, 0.0), &glyphs, line.font, text, size as f32, false);
            s.set_stroke(None);
        }
        s.pop();
        (true, written)
    }

    /// Whether glyph `g` (index `gi` of `layout`) is written as text by [`Self::glyph_text`],
    /// not left as an outline: its font can be embedded and draws it as laid out
    /// ([`looks_as_laid_out`]), it isn't an SVG glyph, and it stands for characters (a kashida stands for none), as a list marker's or a line-break
    /// hyphen's glyphs do. Glyphs that draw nothing count, and so do those without a size that text
    /// can be written at ([`has_a_text_size`]), whose outlines are painted beside the others' text.
    fn writes_as_text(&mut self, layout: &TextLayout, gi: usize, g: &vectorcraft_text::PositionedGlyph) -> bool {
        g.outline.elements().is_empty() || (stands_for_characters(layout, gi, g) && self.font(g.font_id).is_some())
    }

    /// What [`Self::text`] draws of type `n` (`t`) as paths beside the characters it writes as text,
    /// in a pattern's tile placed by `placed`, found without writing any of it.
    pub(super) fn type_art(&self, n: &Node, t: &TextObject, placed: Affine) -> vectorcraft_effects::TypePieces {
        let (resolved, layout) = super::text_layout(self.doc, t);
        let t = &*resolved;
        // The units per em of the font of a face that can be embedded.
        let embedded = |id: u32| match self.fonts.get(&id) {
            Some(font) => font.as_ref().map(|(_, upem)| *upem),
            None => {
                let face = vectorcraft_text::FontDb::global().face_by_id(id)?;
                matches!(face.embedding(), Embedding::Subset).then(|| face.units_per_em())
            }
        };
        let plain = t.ruby.is_empty() && !t.stacks_warichu();
        // A fill and stroke, or a see-through fill, of the object's own can be the characters' own.
        let own_both = fill_stroke_text(n, t, &layout, placed).filter(|_| plain);
        let own_fill = see_through_fill(n, t, &layout).filter(|_| plain && own_both.is_none());
        // Type in a tile has no tags, so it is written without spaces between its words.
        let glyphs = RunGlyphs::new(&layout, t.runs.len());
        // They paint the outlines of the lines that are left out of the text.
        let left_out = if own_both.is_some() || own_fill.is_some() {
            lines_left_out(&layout, &glyphs, t.runs.len(), &t.plain_text(), placed * t.xf, &embedded)
        } else {
            HashSet::new()
        };
        let as_text = |gi: usize, g: &PositionedGlyph| {
            // A color glyph has no outline either, and its art is drawn where it isn't text.
            (g.outline.elements().is_empty() && g.colour.is_none())
                || (!glyphs.clusters.bent(g)
                    && !left_out.contains(&gi)
                    && stands_for_characters(&layout, gi, g)
                    && embedded(g.font_id).is_some_and(|upem| has_a_text_size(g, upem)))
        };
        // The see-through fill also fills the bars and the characters that aren't written as text. A fill
        // and stroke count on all the outlines where some of the characters aren't.
        let (below, above) = n.appearance.split_contents();
        let as_runs = |_: &_| layout.glyphs.iter().enumerate().all(|(gi, g)| as_text(gi, g));
        let (own, items) = if let Some((fill, ..)) = own_both.filter(as_runs) {
            (Some(fill), vec![])
        } else if let Some(fill) = own_fill {
            (Some(fill), [below, above.get(1..).unwrap_or_default()].concat())
        } else {
            (None, n.appearance.items.clone())
        };
        let filled = own.map(|fill| filled_with(t, &fill.paint));
        let t = filled.as_ref().unwrap_or(t);
        // The runs whose fill can be drawn on the characters' outlines.
        let colored: HashSet<usize> = layout.glyphs.iter().filter(|g| paints_itself(g)).map(|g| g.run).collect();
        let markers = markers_by_glyph(&layout);
        let text = plain.then(|| t.plain_text() + BREAK_HYPHENS);
        let outlined: HashSet<usize> = t
            .runs
            .iter()
            .enumerate()
            .filter(|(i, run)| {
                let joined = fill_bars_together(&run.style)
                    || text.as_deref().is_some_and(|text| {
                        fill_spans_overlap(&run.style, (glyphs.of(*i), &glyphs), &layout, &markers, text, |g| {
                            looks_as_laid_out(g).then(|| embedded(g.font_id)).flatten()
                        })
                    });
                self.may_fill_outlines(&run.style, colored.contains(i), joined)
            })
            .map(|(i, _)| i)
            .collect();
        vectorcraft_effects::type_beside_text(n, t, &layout, &items, &mut |_, gi, g| plain && !outlined.contains(&g.run) && as_text(gi, g))
    }

    /// The font that writes glyph `g` as text, as [`Self::font`] gives it; `None` for a glyph that
    /// text doesn't show as laid out ([`looks_as_laid_out`]), with a warning unless it is a missing one.
    fn text_font(&mut self, g: &PositionedGlyph) -> Option<(krilla::text::Font, f64)> {
        if looks_as_laid_out(g) {
            return self.font(g.font_id);
        }
        self.warn_of_unused_colors(g);
        None
    }

    /// Warn that glyph `g`, which doesn't look as its font has it ([`looks_as_laid_out`]), has colors that
    /// are left out. A missing glyph has none.
    fn warn_of_unused_colors(&mut self, g: &PositionedGlyph) {
        if g.gid != 0
            && let Some(face) = vectorcraft_text::FontDb::global().face_by_id(g.font_id)
        {
            self.warn(format!(
                "the font “{} {}” has color glyphs that are too large or can't be used: their characters are left out of the text, and any outlines they have are drawn where they show",
                face.family, face.style
            ));
        }
    }

    /// Warn of the colors left out ([`Self::warn_of_unused_colors`]) for those of `glyphs` (of `layout`,
    /// with their indices) that show in the page. `text` is the type's plain text. A list marker's glyphs
    /// and the hyphens of broken lines stand for characters of their own.
    fn warn_of_unused_colors_in<'g>(&mut self, layout: &TextLayout, glyphs: impl Iterator<Item = (usize, &'g PositionedGlyph)>, text: &str) {
        let mut marker: Option<(usize, Vec<Option<std::ops::Range<usize>>>)> = None;
        for (gi, g) in glyphs.filter(|(_, g)| !g.off_path && !looks_as_laid_out(g)) {
            let characters = if let Some(m) = (g.len == 0).then(|| layout.marker_of(gi)).flatten() {
                if marker.as_ref().is_none_or(|(start, _)| *start != m.glyphs.start) {
                    marker = Some((m.glyphs.start, marker_chars(layout, m)));
                }
                let range = marker.as_ref().and_then(|(start, chars)| chars.get(gi.checked_sub(*start)?).cloned().flatten());
                range.and_then(|r| m.text.get(r))
            } else if let Some(hyphen) = break_hyphen(g) {
                BREAK_HYPHENS.get(hyphen)
            } else {
                text.get(g.byte..g.byte + g.len)
            };
            if !draws_nothing(g, characters.unwrap_or_default()) {
                self.warn_of_unused_colors(g);
            }
        }
    }

    /// The font of face `id` for real text and its units per em; `None` (with a warning) when its
    /// licence doesn't allow embedding it as a subset, or it can't be read.
    fn font(&mut self, id: u32) -> Option<(krilla::text::Font, f64)> {
        if let Some(f) = self.fonts.get(&id) {
            return f.clone();
        }
        let Some(face) = vectorcraft_text::FontDb::global().face_by_id(id) else {
            self.fonts.insert(id, None);
            return None;
        };
        let name = format!("{} {}", face.family, face.style);
        let font = match face.embedding() {
            Embedding::Subset => {
                // A named instance of a variable font is embedded instanced (its own outlines and
                // widths, not the default instance's).
                let source = face.subset_source().ok_or(write::WriteError::InvalidFont);
                match source.and_then(|(data, index)| write::font(&data, index, Some(face.variations()))) {
                    Ok(font) => Some((font, face.units_per_em())),
                    Err(error) => {
                        self.warn(format!("the font “{name}” can't be embedded ({error}): its text is exported as outlines"));
                        None
                    }
                }
            }
            Embedding::Whole => {
                self.warn(format!(
                    "the font “{name}” may only be embedded whole, and fonts are embedded as subsets: its text is exported as outlines"
                ));
                None
            }
            Embedding::Forbidden => {
                self.warn(format!("the licence of the font “{name}” doesn't allow embedding: its text is exported as outlines"));
                None
            }
        };
        self.fonts.insert(id, font.clone());
        font
    }

    /// The page to draw color glyph `art` on, in the space of `s`: `page`, or the part of it round
    /// the art when a mask covering all of `page` can't be written. The page of type scaled down
    /// very far is too large in the type's own space.
    fn glyph_page(&self, s: &Surface, art: &Node, page: Rect) -> Rect {
        // Masks are filled one unit past the page (`cover`).
        let fits = |b: Rect| writable(s, Affine::IDENTITY, b.inflate(1.0, 1.0));
        if fits(page) {
            return page;
        }
        let Some(art) = art.visual_bounds_with(&self.symbols) else { return page };
        let part = |b: Rect| if page.is_finite() { page.intersect(b) } else { b };
        // With a little room where it fits, so that the edge of a mask does not soften the edge of
        // the art. Without it, `cover` leaves out as much of its margin as can't be written.
        let roomy = part(art.inflate(art.width() / 100.0, art.height() / 100.0));
        if fits(roomy) { roomy } else { part(art) }
    }
}

/// Is `g` drawn from its font's SVG document, which the PDF writer can't draw as a font's glyph?
fn is_svg_glyph(g: &vectorcraft_text::PositionedGlyph) -> bool {
    vectorcraft_text::FontDb::global().is_svg_glyph(g.font_id, g.gid)
}

/// Does `g` show a bitmap that its font keeps for another glyph, perhaps mirrored? The PDF writer
/// doesn't draw one as a font's glyph: its text would show the font's plain outline, if it has one.
fn shows_other_glyph(g: &PositionedGlyph) -> bool {
    g.image.as_ref().is_some_and(|image| image.from_other_glyph)
}

/// Does text show glyph `g` as the layout has it? Not a missing glyph, nor one laid out as its
/// outline whose font has COLR layers or a bitmap for it that the layout leaves out: the PDF writer
/// draws the font's own layers or bitmap in text, invisible text included.
fn looks_as_laid_out(g: &PositionedGlyph) -> bool {
    let coloured = g.image.is_some() || g.colour.is_some();
    g.gid != 0 && (coloured || !vectorcraft_text::FontDb::global().has_layers_or_bitmap(g.font_id, g.gid))
}

/// Is there nothing to write or draw for glyph `g`, which stands for `characters`? So it is for
/// control and format characters (soft hyphens too) and glyphs with no ink. Not for spaces, which text
/// extraction needs, nor for a glyph without an outline whose colours the layout leaves out
/// ([`looks_as_laid_out`]): its characters are missing from what shows.
fn draws_nothing(g: &PositionedGlyph, characters: &str) -> bool {
    if g.image.is_some() || g.colour.is_some() || !g.outline.elements().is_empty() {
        return false;
    }
    let Some(first) = characters.chars().next().filter(|c| !c.is_control()) else { return true };
    if first.is_whitespace() {
        return false;
    }
    if g.gid == 0 || looks_as_laid_out(g) {
        return true;
    }
    // Shapers put the space's glyph in place of a format character, which can follow a letter that has
    // a glyph of its own. A letter that the font gives the space's glyph too is missing.
    let letter = characters.chars().find(|c| !vectorcraft_text::is_format_control(*c));
    characters.chars().any(vectorcraft_text::is_format_control)
        && vectorcraft_text::FontDb::global()
            .face_by_id(g.font_id)
            .is_some_and(|face| face.glyph_for(' ') == g.gid && letter.is_none_or(|c| face.glyph_for(c) != g.gid))
}

/// Is `g` drawn beside the text, its characters written as invisible text?
fn written_unseen(g: &PositionedGlyph) -> bool {
    g.bend.is_some() || shows_other_glyph(g)
}

/// Whether glyph `g` (index `gi` of `layout`) can be written as text where its font can be embedded
/// ([`Exporter::writes_as_text`]).
fn stands_for_characters(layout: &TextLayout, gi: usize, g: &PositionedGlyph) -> bool {
    looks_as_laid_out(g) && !is_svg_glyph(g) && (g.len > 0 || layout.marker_of(gi).is_some() || break_hyphen(g).is_some())
}

/// Whether glyph `g`, from a font of `upem` units per em, has a size that text can be written at: its
/// transform neither flattens it nor makes it extremely small or large.
fn has_a_text_size(g: &PositionedGlyph, upem: f64) -> bool {
    let [_, _, c, d, ..] = g.xf.as_coeffs();
    let det = g.xf.determinant();
    det.is_finite() && det.abs() > 1e-9 && (1e-3..=1e5).contains(&(upem * c.hypot(d)))
}

/// The size that glyph `g`, from a font of `upem` units per em, is written at, that size's glyph space
/// (y down) in text space, and the glyph's advance in it.
fn glyph_space(g: &PositionedGlyph, upem: f64) -> (f64, Affine, f64) {
    let [a, b, c, d, ..] = g.xf.as_coeffs();
    let (sx, sy) = (a.hypot(b), c.hypot(d));
    (upem * sy, g.xf * Affine::scale(1.0 / sy), g.advance * sy / sx)
}

/// The pen position in `line`, if the frames match or the glyph must stay with its cluster.
fn pen_in(line: Affine, frame: Affine, keep_cluster: bool) -> Option<Point> {
    let [a, b, c, d, e, f] = (line.inverse() * frame).as_coeffs();
    let same = (a - 1.0).abs() < 1e-6 && b.abs() < 1e-6 && c.abs() < 1e-6 && (d - 1.0).abs() < 1e-6;
    (same || keep_cluster).then_some(Point::new(e, f))
}

/// The glyphs of a type object by the run they came from, and how their clusters are written.
struct RunGlyphs<'a> {
    by_run: ByRun<'a, PositionedGlyph>,
    clusters: ClusterParts,
    /// In a tagged paragraph whose characters are read from its glyphs: the glyphs to write a space
    /// after ([`word_spaces`]). `None` for other type, which is written without such spaces.
    spaces: Option<HashMap<usize, SpacePlace>>,
}

impl<'a> RunGlyphs<'a> {
    /// The glyphs of `layout`, the type of `runs` runs.
    fn new(layout: &'a TextLayout, runs: usize) -> Self {
        Self { by_run: ByRun::new(&layout.glyphs, runs, |g| g.run), clusters: ClusterParts::new(layout), spaces: None }
    }

    /// Where to write a space after glyph `gi`, if one goes there.
    fn space_after(&self, gi: usize) -> Option<SpacePlace> {
        self.spaces.as_ref()?.get(&gi).copied()
    }

    /// The text that replaces what glyph `g` stands for in `text`: a soft hyphen for the hyphen that
    /// breaks a word of a tagged paragraph (`hyphen`), or else what [`ClusterParts::replacement`] gives.
    fn replacement<'t>(&self, g: &PositionedGlyph, hyphen: bool, text: &'t str) -> Option<&'t str> {
        if hyphen && self.spaces.is_some() { Some("\u{ad}") } else { self.clusters.replacement(g, text) }
    }

    /// The glyphs of run `run` with their indices, as [`ByRun::of`] gives them.
    fn of(&self, run: usize) -> impl Iterator<Item = (usize, &'a PositionedGlyph)> + '_ {
        self.by_run.of(run)
    }
}

/// The glyphs of clusters of the text (a letter with its marks, a syllable) that aren't written like the
/// others. Each glyph stands for all the characters of its cluster, so parts written on their own would
/// repeat them. A cluster's glyphs of one run are named by the run and the cluster's first byte.
#[derive(Default)]
struct ClusterParts {
    /// Those that can't all be written in one line: on a curved path each is turned by its own angle.
    apart: HashSet<(usize, usize)>,
    /// Those with a glyph that is bent along a path.
    bent: HashSet<(usize, usize)>,
    /// The first bytes of the clusters with glyphs of several runs (a mark painted apart from its letter).
    shared: HashSet<usize>,
    /// The run whose glyphs have written the characters of a shared cluster, by the cluster's first byte.
    read_by: RefCell<HashMap<usize, usize>>,
}

impl ClusterParts {
    fn new(layout: &TextLayout) -> Self {
        let mut parts = Self::default();
        let drawn: Vec<&PositionedGlyph> = layout.glyphs.iter().filter(|g| g.len > 0 && g.gid != 0 && !g.off_path).collect();
        for cluster in drawn.chunk_by(|a, b| (a.byte, a.len) == (b.byte, b.len)) {
            parts.bent.extend(cluster.iter().filter(|g| g.bend.is_some()).map(|g| (g.run, g.byte)));
            if cluster.len() == 1 {
                continue;
            }
            let mut first_by_run: HashMap<usize, &PositionedGlyph> = HashMap::new();
            for g in cluster {
                let key = (g.run, g.byte);
                first_by_run
                    .entry(g.run)
                    .and_modify(|first| {
                        if !in_one_line(first, g) {
                            parts.apart.insert(key);
                        }
                    })
                    .or_insert(g);
            }
            if first_by_run.len() > 1 {
                parts.shared.extend(cluster.first().map(|g| g.byte));
            }
        }
        parts
    }

    /// The pen position of glyph `g` in a line, both given by their size and frame ([`glyph_space`]);
    /// `None` where it is turned or sized otherwise. `last` is the line's latest glyph: one of the same
    /// cluster keeps `g` in the line, however slightly the line's first glyph differs.
    fn pen_in_line(&self, line: (f64, Affine), glyph: (f64, Affine), last: Option<&PositionedGlyph>, g: &PositionedGlyph) -> Option<Point> {
        let keep_cluster =
            g.len > 0 && last.is_some_and(|last| (last.run, last.byte, last.len) == (g.run, g.byte, g.len)) && !self.apart.contains(&(g.run, g.byte));
        let same_size = (line.0 - glyph.0).abs() < 1e-6;
        (same_size || keep_cluster).then(|| pen_in(line.1, glyph.1, keep_cluster)).flatten()
    }

    /// Note that glyph `g` is written: the other runs' glyphs of its cluster stand for nothing more.
    fn written(&self, g: &PositionedGlyph) {
        if g.len > 0 && self.shared.contains(&g.byte) {
            self.read_by.borrow_mut().entry(g.byte).or_insert(g.run);
        }
    }

    /// Whether glyph `g`, or another of its cluster and run, is bent along a path.
    fn bent(&self, g: &PositionedGlyph) -> bool {
        g.bend.is_some() || (g.len > 0 && self.bent.contains(&(g.run, g.byte)))
    }

    /// The text that replaces what glyph `g` and the others of its cluster and run stand for in `text`:
    /// nothing where another run has written it; `None` where the glyphs are written with their own text.
    fn replacement<'t>(&self, g: &PositionedGlyph, text: &'t str) -> Option<&'t str> {
        let shared = self.shared.contains(&g.byte);
        if g.len == 0 {
            None
        } else if shared && self.read_by.borrow().get(&g.byte).is_some_and(|&run| run != g.run) {
            Some("")
        } else if shared || self.apart.contains(&(g.run, g.byte)) {
            text.get(g.byte..g.byte + g.len)
        } else {
            None
        }
    }
}

/// Whether glyphs `a` and `b` can be written in one line ([`GlyphLine`]).
fn in_one_line(a: &PositionedGlyph, b: &PositionedGlyph) -> bool {
    // The most units per em a font has: no font's size differs more.
    let ((size, line, _), (other, frame, _)) = (glyph_space(a, 16384.0), glyph_space(b, 16384.0));
    a.line == b.line && a.font_id == b.font_id && (size - other).abs() < 1e-6 && pen_in(line, frame, false).is_some()
}

/// The replacement text around the glyphs being written.
#[derive(Default)]
struct Replacement<'t> {
    /// The first byte of the cluster it replaces.
    of: Option<usize>,
    /// Its text until the first of the glyphs is written.
    pending: Option<&'t str>,
    open: bool,
}

impl<'t> Replacement<'t> {
    /// End this one, and get ready for `next`, a cluster's first byte and its text.
    fn next(&mut self, s: &mut Surface, next: Option<(usize, &'t str)>) {
        if self.open
            && let Err(e) = s.end_replacement_text()
        {
            log::error!("PDF replacement text not ended: {e}");
        }
        *self = Self { of: next.map(|(of, _)| of), pending: next.map(|(_, text)| text), open: false };
    }

    /// Start it, unless it is open already.
    fn start(&mut self, s: &mut Surface) {
        if let Some(text) = self.pending.take() {
            match s.start_replacement_text(text) {
                Ok(()) => self.open = true,
                Err(e) => log::error!("PDF replacement text not started: {e}"),
            }
        }
    }
}

/// Glyphs written together in one PDF text object.
struct GlyphLine {
    font: krilla::text::Font,
    group: TextGroup,
    /// Glyph id, position and horizontal advance (in glyph space), and the characters it
    /// stands for (bytes of the plain text, or of the list marker's text).
    glyphs: Vec<(u32, Point, f64, std::ops::Range<usize>)>,
}

/// The first glyph's placement and source in a PDF text object.
#[derive(Clone, Copy)]
struct TextGroup {
    /// The layout line (or vertical column); offsets alone do not identify a line.
    line: usize,
    face: u32,
    /// The list marker the glyphs belong to, by its first glyph's index in the layout
    /// ([`TextLayout::marker_of`]); `None` for glyphs of the plain text.
    marker: Option<usize>,
    /// Whether the glyph is a line-break hyphen, which has a text object of its own.
    hyphen: bool,
    /// The first byte of the cluster whose replacement text the glyphs share ([`ClusterParts::replacement`]).
    replaced: Option<usize>,
    size: f64,
    /// The glyph space (krilla's, y down, at `size`) → text space, at the line's start.
    frame: Affine,
}

impl TextGroup {
    /// Start a group at this glyph and return its advance in the group's space.
    fn of(g: &PositionedGlyph, upem: f64, marker: Option<&ListMarker>, hyphen: bool, replaced: Option<usize>) -> (Self, f64) {
        let (size, frame, advance) = glyph_space(g, upem);
        (Self { line: g.line, face: g.font_id, marker: marker.map(|m| m.glyphs.start), hyphen, replaced, size, frame }, advance)
    }

    /// Place glyph `g`, which would start the group `next`, in this group if they can share a text
    /// object. `last` is this group's latest glyph: offset marks stay with their cluster
    /// ([`ClusterParts::pen_in_line`]).
    fn position(self, next: Self, clusters: &ClusterParts, last: Option<&PositionedGlyph>, g: &PositionedGlyph) -> Option<Point> {
        let of = |group: Self| (group.line, group.face, group.marker, group.replaced);
        if self.hyphen || next.hyphen || of(self) != of(next) {
            return None;
        }
        clusters.pen_in_line((self.size, self.frame), (next.size, next.frame), last, g)
    }
}

/// Whether a line of glyphs of `size` can be written, `pens` being their pen positions and advances in
/// its glyph space, which `placed` places: no pen position, size or spacing (in thousandths of an em)
/// is beyond [`MAX_COORD`](super::exporter::MAX_COORD).
fn line_fits(placed: Affine, size: f64, pens: &[(Point, f64)]) -> bool {
    let reach =
        pens.iter().fold(Rect::new(0.0, -size, 0.0, size), |r, (p, advance)| r.union_pt((p.x, p.y - size)).union_pt((p.x + advance, p.y + size)));
    // As the text's operators hold it.
    let spacing = |length: f64| f64::from((length / size) as f32) * 1000.0;
    let next = |i: usize, (p, advance): &(Point, f64)| pens.get(i + 1).map_or(p.x + advance, |(n, _)| n.x);
    writable_through(placed, reach) && pens.iter().enumerate().all(|(i, pen)| in_range(&[spacing(next(i, pen) - pen.0.x), spacing(-pen.0.y)]))
}

/// The glyphs of `layout` in the lines that [`Exporter::glyph_text`] leaves out of the text it writes
/// because they can't be written ([`line_fits`]), in the type's space placed by `placed`. `text` is the
/// plain text of its runs, by whose glyphs it reads them (`glyphs`), and `upem` gives the units per em of
/// the font of a face that can be embedded.
fn lines_left_out(
    layout: &TextLayout,
    glyphs: &RunGlyphs,
    runs: usize,
    text: &str,
    placed: Affine,
    upem: &dyn Fn(u32) -> Option<f64>,
) -> HashSet<usize> {
    /// A [`GlyphLine`] as far as its place goes.
    struct Line {
        group: TextGroup,
        pens: Vec<(Point, f64)>,
        glyphs: Vec<usize>,
    }
    let mut left = HashSet::new();
    let mut end = |line: Option<Line>| {
        if let Some(l) = line
            && !line_fits(placed * l.group.frame, l.group.size, &l.pens)
        {
            left.extend(l.glyphs);
        }
    };
    for run in 0..runs {
        let mut line: Option<Line> = None;
        for (gi, g) in glyphs.of(run) {
            let space = || g.len > 0 && text.get(g.byte..).and_then(|t| t.chars().next()).is_some_and(|c| c.is_whitespace() && !c.is_control());
            let drawn = !g.outline.elements().is_empty() || space();
            if g.off_path || glyphs.clusters.bent(g) || !drawn || !stands_for_characters(layout, gi, g) {
                continue;
            }
            let Some(upem) = upem(g.font_id).filter(|upem| has_a_text_size(g, *upem)) else { continue };
            let marker = (g.len == 0).then(|| layout.marker_of(gi)).flatten();
            let hyphen = marker.is_none() && break_hyphen(g).is_some();
            let replaced = glyphs.clusters.replacement(g, text).map(|_| g.byte);
            let (group, advance) = TextGroup::of(g, upem, marker, hyphen, replaced);
            let pen = line.as_ref().and_then(|l| {
                let last = l.glyphs.last().and_then(|&i| layout.glyphs.get(i));
                l.group.position(group, &glyphs.clusters, last, g)
            });
            if pen.is_none() {
                end(line.replace(Line { group, pens: vec![], glyphs: vec![] }));
            }
            if let Some(l) = line.as_mut() {
                l.pens.push((pen.unwrap_or(Point::ORIGIN), advance));
                l.glyphs.push(gi);
            }
            if hyphen {
                end(line.take());
            }
        }
        end(line);
    }
    left
}

/// The space written after a word of a tagged paragraph ([`word_spaces`]).
const WORD_SPACE: &str = " ";

/// Where the space after a word of a tagged paragraph is, in text space.
#[derive(Clone, Copy)]
struct SpacePlace {
    /// How far above the baseline.
    raise: f64,
    /// The room up to the next word. A wider space is narrowed to it ([`NARROWEST_SPACE`]).
    gap: f64,
    /// Whether it is to the left of the glyph it follows, as in right-to-left type.
    left: bool,
    /// How much wider than it is high the em of the glyph it follows is drawn ([`stretch_along`]).
    stretch: f64,
}

/// The least width of a space that is narrowed to the gap it is in, as a part of the height of the em. It
/// starts over the word before it where the gap is narrower still. A space that is no wider keeps its width.
const NARROWEST_SPACE: f64 = 0.1;

/// The glyphs of `layout`, the type `t`, after which a tagged paragraph has a space, and where that is.
/// `glyphs`, by run, are in the order of their characters. A space goes where a line or paragraph break or
/// a tab sets two words apart and neither has a space of its own there, after the last word when such a
/// character follows it, and after a list marker. The space is on the baseline before text less than three
/// ems (of that text or of the first glyph of the line, whichever is larger) away, as `t` is placed and
/// without the tracking: an import keeps type so far apart on one line. At the end of a line, and before
/// text further away, it is above the line: readers that go by position take a space at the end of a line's
/// baseline for one where the line wraps.
fn word_spaces(layout: &TextLayout, glyphs: &RunGlyphs, t: &TextObject) -> HashMap<usize, SpacePlace> {
    let text = t.plain_text();
    let db = vectorcraft_text::FontDb::global();
    let mut upems: HashMap<u32, f64> = HashMap::new();
    let mut size = |g: &PositionedGlyph| {
        let upem = upems.entry(g.font_id).or_insert_with(|| db.face_by_id(g.font_id).map_or(1000.0, |face| face.units_per_em()));
        glyph_space(g, *upem).0
    };
    let mut largest: HashMap<usize, f64> = HashMap::new();
    for g in layout.glyphs.iter().filter(|g| !g.off_path) {
        let of_line = largest.entry(g.line).or_default();
        *of_line = of_line.max(size(g));
    }
    let own = |g: &PositionedGlyph| text.get(g.byte..g.byte + g.len).unwrap_or_default();
    let written = |g: &PositionedGlyph| g.len > 0 && g.gid != 0 && !g.off_path && !draws_nothing(g, own(g));
    let shown: Vec<(usize, &PositionedGlyph)> = (0..t.runs.len()).flat_map(|i| glyphs.of(i)).filter(|(_, g)| written(g)).collect();
    let mut first_of_line: HashMap<usize, &PositionedGlyph> = HashMap::new();
    for &(_, g) in &shown {
        first_of_line.entry(g.line).or_insert(g);
    }
    let mut spaces = HashMap::new();
    let mut add = |gi: usize, g: &PositionedGlyph, next: Option<&PositionedGlyph>| {
        let on_line = next.filter(|next| next.line == g.line);
        // A list marker stands before the first character of its line.
        let first = first_of_line.get(&g.line).copied().filter(|_| g.len > 0).unwrap_or(g);
        // The next word is to the right of a right-to-left letter that stands alone in left-to-right type.
        let left = g.rtl && on_line.is_none_or(|next| is_left_of(next, g));
        let near = on_line.and_then(|next| {
            let between = if left { next } else { g };
            let apart = next.origin - g.origin;
            let limit = size(first).max(size(next)) * 3.0 / stretch_along(t.xf, apart);
            (apart.hypot() - between.width < limit).then(|| (apart.hypot() - between.advance).max(0.0))
        });
        let (raise, gap) = match near {
            Some(gap) => (0.0, gap),
            None => (largest.get(&g.line).copied().unwrap_or_default(), f64::INFINITY),
        };
        let stretch = stretch_along(t.xf * g.xf, craft_geom::Vec2::new(1.0, 0.0));
        spaces.insert(gi, SpacePlace { raise, gap, left, stretch });
    };
    for (i, &(gi, g)) in shown.iter().enumerate() {
        let next = shown.get(i + 1).map(|&(_, next)| next);
        let after = text.get(g.byte + g.len..).unwrap_or_default();
        let apart = match next {
            Some(next) => {
                let between = text.get(g.byte + g.len..next.byte).unwrap_or_default();
                between.contains(char::is_whitespace) && !own(next).starts_with(char::is_whitespace)
            }
            None => after.starts_with(char::is_whitespace),
        };
        if apart && !own(g).ends_with(char::is_whitespace) {
            add(gi, g, next);
        }
    }
    for m in &layout.markers {
        let mut drawn = m.glyphs.clone().zip(marker_chars(layout, m)).filter_map(|(gi, range)| {
            let g = layout.glyphs.get(gi).filter(|g| !g.off_path)?;
            Some((gi, g, m.text.get(range?)?))
        });
        let Some((gi, g, characters)) = drawn.next_back() else { continue };
        let first = first_of_line.get(&g.line).copied();
        if !characters.ends_with(char::is_whitespace) && !first.is_some_and(|first| own(first).starts_with(char::is_whitespace)) {
            add(gi, g, first);
        }
    }
    spaces
}

/// How much longer `xf` makes a length along `dir` than it makes the height of type set in that direction,
/// across it. 1 for a transform that stretches nothing one way.
fn stretch_along(xf: Affine, dir: craft_geom::Vec2) -> f64 {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let drawn = (a * dir.x + c * dir.y).hypot(b * dir.x + d * dir.y);
    if dir.hypot() > 0.0 { drawn * drawn / (dir.hypot2() * xf.determinant().abs()) } else { 1.0 }
}

/// Whether glyph `other` starts to the left of glyph `g`, along the baseline of `g`.
fn is_left_of(other: &PositionedGlyph, g: &PositionedGlyph) -> bool {
    let [x, y, ..] = g.xf.as_coeffs();
    let to = other.origin - g.origin;
    to.x * x + to.y * y < 0.0
}

/// The space after glyph `g`, whose font `font` has `upem` units per em, as a line of its own at `at`
/// ([`word_spaces`]). It is set narrower where the gap has no room for it: an import starts another type
/// object at a glyph that is far over the one before it. `text` ends with [`WORD_SPACE`] and
/// [`BREAK_HYPHENS`]. `None` when the font has no space or draws something for it.
fn word_space(font: krilla::text::Font, g: &PositionedGlyph, upem: f64, at: SpacePlace, text: &str) -> Option<GlyphLine> {
    let db = vectorcraft_text::FontDb::global();
    let face = db.face_by_id(g.font_id)?;
    let gid = face.glyph_for(' ');
    if gid == 0 || !db.outline(&face, gid).elements().is_empty() || db.has_layers_or_bitmap(g.font_id, gid) {
        return None;
    }
    let (mut group, advance) = TextGroup::of(g, upem, None, false, None);
    let full = face.advance(gid) / upem * group.size;
    // Glyph space is stretched along the line by the horizontal scale.
    let [a, b, c, d, ..] = g.xf.as_coeffs();
    let gap = at.gap * c.hypot(d) / a.hypot(b);
    let narrowed = full.min(gap.max(group.size * NARROWEST_SPACE / at.stretch));
    // Upright glyphs of vertical type follow each other down the column.
    let (place, width) = match (g.upright, at.left) {
        (true, _) => ((at.raise, group.size), full),
        (_, true) => ((-gap.min(narrowed), -at.raise), narrowed),
        _ => ((advance + gap.min(narrowed) - narrowed, -at.raise), narrowed),
    };
    group.frame *= Affine::translate(place);
    if width > 0.0 && width < full {
        group.frame *= Affine::scale_non_uniform(width / full, 1.0);
    }
    let end = text.len().checked_sub(BREAK_HYPHENS.len())?;
    let range = end.checked_sub(WORD_SPACE.len())?..end;
    Some(GlyphLine { font, group, glyphs: vec![(gid, Point::ORIGIN, full, range)] })
}

/// The characters a line-break hyphen can stand for, as real text: '-' and U+2010 (HYPHEN).
const BREAK_HYPHENS: &str = "-\u{2010}";

/// The bytes of [`BREAK_HYPHENS`] that glyph `g` stands for when it is a hyphen the layout adds
/// where it breaks a line inside a word: a glyph that stands for no character of the text (length
/// 0) and that its face's character map gives to '-' or, failing that, to U+2010. `None` for any
/// other glyph, kashida tatweels included.
pub(super) fn break_hyphen(g: &PositionedGlyph) -> Option<std::ops::Range<usize>> {
    if g.len != 0 || g.gid == 0 {
        return None;
    }
    let face = vectorcraft_text::FontDb::global().face_by_id(g.font_id)?;
    BREAK_HYPHENS.char_indices().find(|&(_, c)| face.glyph_for(c) == g.gid).map(|(i, c)| i..i + c.len_utf8())
}

/// The text a glyph stands for, with its byte range in the writer's source string.
struct GlyphSource<'a> {
    range: std::ops::Range<usize>,
    characters: &'a str,
    hyphen: bool,
}

/// Cache the byte ranges of the current list marker's glyphs.
type MarkerChars = Option<(usize, Vec<Option<std::ops::Range<usize>>>)>;

/// Find a glyph's characters in the plain text, a list marker, or the appended hyphens.
fn glyph_source<'a>(
    layout: &TextLayout,
    gi: usize,
    g: &PositionedGlyph,
    marker: Option<&'a ListMarker>,
    text: &'a str,
    cached: &mut MarkerChars,
) -> GlyphSource<'a> {
    if let Some(m) = marker {
        if cached.as_ref().is_none_or(|(start, _)| *start != m.glyphs.start) {
            *cached = Some((m.glyphs.start, marker_chars(layout, m)));
        }
        let range = cached.as_ref().and_then(|(start, chars)| chars.get(gi.checked_sub(*start)?).cloned().flatten()).unwrap_or(0..0);
        return GlyphSource { characters: m.text.get(range.clone()).unwrap_or_default(), range, hyphen: false };
    }
    let hyphen = break_hyphen(g);
    let hyphens_at = text.len().saturating_sub(BREAK_HYPHENS.len());
    let range = hyphen.as_ref().map_or(g.byte..g.byte + g.len, |h| hyphens_at + h.start..hyphens_at + h.end);
    GlyphSource { characters: text.get(range.clone()).unwrap_or_default(), range, hyphen: hyphen.is_some() }
}

/// Whether the drawn glyphs are written in character order in a single pass per run, no two runs
/// drawing glyphs of the same characters (a harakat painted apart from its letter).
fn glyphs_in_reading_order(layout: &TextLayout, runs: usize) -> bool {
    let glyphs = ByRun::new(&layout.glyphs, runs, |g| g.run);
    let mut previous = None;
    for (_, g) in (0..runs).flat_map(|i| glyphs.of(i)).filter(|(_, g)| !g.off_path) {
        if written_unseen(g) {
            return false;
        }
        if g.len > 0 {
            if previous.is_some_and(|(byte, run)| g.byte < byte || (g.byte == byte && g.run != run)) {
                return false;
            }
            previous = Some((g.byte, g.run));
        }
    }
    true
}

/// The plain text between the first and last visible glyph, excluding overset text, ruby readings,
/// and characters covered only by off-path glyphs. Keep line breaks and other characters without
/// glyphs. Insert visible list markers before their lines and inline graphics' text at their
/// positions in `text`.
fn shown_text(text: &str, layout: &TextLayout, inline: Vec<(usize, String)>) -> String {
    let drawn = || layout.glyphs.iter().filter(|g| g.len > 0 && !g.off_path);
    let (Some(start), Some(end)) = (drawn().map(|g| g.byte).min(), drawn().map(|g| g.byte + g.len).max()) else { return String::new() };
    let mut line_start: HashMap<usize, usize> = HashMap::new();
    for g in drawn() {
        line_start.entry(g.line).and_modify(|at| *at = g.byte.min(*at)).or_insert(g.byte);
    }
    let marker = |m: &ListMarker| {
        let glyph = layout.glyphs.get(m.glyphs.clone())?.iter().find(|g| !g.off_path)?;
        Some((*line_start.get(&glyph.line)?, format!("{} ", m.text)))
    };
    let mut added: Vec<(usize, String)> = layout.markers.iter().filter_map(marker).collect();
    added.extend(inline.into_iter().filter(|(at, _)| (start..end).contains(at)));
    // A marker stays before the inline graphic its line starts with.
    added.sort_by_key(|(at, _)| *at);
    // The bytes of the characters that only glyphs off the path stand for.
    let bytes = |off_path| layout.glyphs.iter().filter(move |g| g.off_path == off_path).flat_map(|g| g.byte..g.byte + g.len);
    let mut hidden: HashSet<usize> = bytes(true).collect();
    if !hidden.is_empty() {
        bytes(false).for_each(|at| {
            hidden.remove(&at);
        });
    }
    let own = |range: std::ops::Range<usize>| {
        let characters = text.get(range.clone()).unwrap_or_default().char_indices();
        characters.filter(|(at, c)| *c != INLINE_CHAR && !hidden.contains(&(range.start + at))).map(|(_, c)| c).collect::<String>()
    };
    let (mut out, mut from) = (String::new(), start);
    for (at, characters) in added {
        out.push_str(&own(from..at));
        out.push_str(&characters);
        from = at;
    }
    out.push_str(&own(from..end));
    out
}

/// The characters of list marker `m` of `layout` that each of its glyphs stands for, as bytes of
/// the marker's text, in the order of [`ListMarker::glyphs`]: `None` for its tab and for a glyph
/// that stands for none of them. A glyph stands for the first character left that the glyph's
/// font maps to that glyph in its character map. When the glyphs that no character maps to (an
/// OpenType feature such as oldstyle figures replaced them) are as many as the characters left,
/// they stand for those characters, in order.
fn marker_chars(layout: &TextLayout, m: &ListMarker) -> Vec<Option<std::ops::Range<usize>>> {
    let db = vectorcraft_text::FontDb::global();
    let mut left: Vec<(std::ops::Range<usize>, char)> = m.text.char_indices().map(|(i, c)| (i..i + c.len_utf8(), c)).collect();
    let mut chars = vec![None; m.glyphs.len()];
    let mut unmapped = vec![];
    for (k, gi) in m.glyphs.clone().enumerate() {
        let Some(g) = layout.glyphs.get(gi).filter(|g| gi != m.tab && g.gid != 0) else { continue };
        let face = db.face_by_id(g.font_id);
        match (left.iter().position(|(_, c)| face.as_ref().is_some_and(|f| f.glyph_for(*c) == g.gid)), chars.get_mut(k)) {
            (Some(at), Some(slot)) => *slot = Some(left.remove(at).0),
            _ => unmapped.push(k),
        }
    }
    if unmapped.len() == left.len() {
        for (k, (range, _)) in unmapped.into_iter().zip(left) {
            if let Some(slot) = chars.get_mut(k) {
                *slot = Some(range);
            }
        }
    }
    chars
}

/// The style of type `n` (`t`, laid out as `layout`) that can be written as its characters' own
/// text, filled then stroked: its fills and strokes are one solid fill under one plain solid
/// stroke (center-aligned, undashed, no brush, arrowheads or width profile), opaque, normal,
/// without effects or overprint, and its characters have no fill, stroke or inline graphic of
/// their own and stand upright and unbent, each at an even scale (as does the type), so the
/// stroke keeps its width and shape as text. The width in text space is within the writer's
/// coordinate limit, the stroke leaves no glyph's inner lobe out (Trim Inner Stroke Lobes), and
/// the glyphs stay apart, stroke included ([`glyphs_overlap`]). → the fill, the stroke and its
/// width in text space. `placed` is the placement of the pattern tiles the type is in.
fn fill_stroke_text<'n>(n: &'n Node, t: &TextObject, layout: &TextLayout, placed: Affine) -> Option<(&'n FillLayer, &'n StrokeLayer, f64)> {
    let [AppearanceItem::Fill(fl), AppearanceItem::Stroke(st)] = n.appearance.items.as_slice() else { return None };
    let solid = |p: &Paint| matches!(p, Paint::Solid { .. });
    let fill_ok = fl.visible && solid(&fl.paint) && fl.opacity >= 1.0 && fl.blend == BlendMode::Normal && fl.effects.is_empty() && !fl.overprint;
    let stroke_ok = st.visible
        && solid(&st.paint)
        && st.width > 0.0
        && st.opacity >= 1.0
        && st.blend == BlendMode::Normal
        && st.effects.is_empty()
        && !st.overprint
        && st.dash.as_ref().is_none_or(|d| !d.is_dashed())
        && vectorcraft_effects::stroke::is_plain(st);
    let runs_ok = t.runs.iter().all(|r| r.style.fill.is_none() && !r.style.has_stroke() && r.inline.is_none());
    let even = |a: Affine| {
        let [a, b, c, d, ..] = a.as_coeffs();
        let (sx, sy) = (a.hypot(b), c.hypot(d));
        sx > 0.0 && (sx - sy).abs() <= 1e-6 * sx.max(sy) && (a * c + b * d).abs() <= 1e-6 * sx * sy
    };
    let scale = t.xf.determinant().abs().sqrt();
    let width = st.width / scale;
    let glyphs_ok = layout.inlines.is_empty()
        && layout.glyphs.iter().all(|g| g.bend.is_none() && g.image.is_none() && g.colour.is_none() && !g.off_path && even(g.xf));
    let eligible = fill_ok && stroke_ok && runs_ok && glyphs_ok && n.appearance.effects.is_empty() && even(t.xf) && in_range(&[width]);
    // With Trim Inner Stroke Lobes on, a stroke whose outline leaves out a glyph's inner lobe is
    // drawn as that trimmed outline, which text can't paint. Lobes are found on the page, where
    // the outline route strokes the type.
    let untrimmed = || layout.glyphs.iter().all(|g| vectorcraft_effects::stroke::is_plain_along_placed(&(t.xf * g.outline.clone()), st, placed));
    (eligible && untrimmed() && !glyphs_overlap(layout, st, width)).then_some((fl, st, width))
}

/// Make `picture`, a color glyph or an inline graphic of `run`, darken what is below it as one picture where the
/// outlines of the characters do ([`vectorcraft_effects::darkens_as_picture`]).
fn darken_picture(run: &vectorcraft_doc::TextRun, picture: &mut Node) {
    if vectorcraft_effects::darkens_as_picture(run, picture) {
        picture.blend = BlendMode::Darken;
    }
}

/// Is `g` a color glyph, which paints itself whatever the fill of its characters?
fn paints_itself(g: &PositionedGlyph) -> bool {
    g.image.is_some() || g.colour.is_some()
}

/// `t` with all of its characters filled with `paint` at full opacity, without overprint.
fn filled_with(t: &TextObject, paint: &Paint) -> TextObject {
    let mut t = t.clone();
    for r in &mut t.runs {
        r.style.fill = paint.clone();
        r.style.fill_opacity = 1.0;
        r.style.overprint_fill = false;
    }
    t
}

/// The fill of type `n` (`t`, laid out as `layout`) that its characters' own text can be filled with
/// in a group of the fill's opacity: the one right over its characters, which have no paint or
/// inline graphic of their own and draw no color glyphs. It is solid, less than opaque, normal, and
/// has no effects or overprint.
fn see_through_fill<'n>(n: &'n Node, t: &TextObject, layout: &TextLayout) -> Option<&'n FillLayer> {
    let ap = &n.appearance;
    let Some(AppearanceItem::Fill(fl)) = ap.split_contents().1.first() else { return None };
    let fill_ok = fl.visible
        && matches!(fl.paint, Paint::Solid { .. })
        && fl.opacity < 1.0
        && fl.blend == BlendMode::Normal
        && fl.effects.is_empty()
        && !fl.overprint
        && ap.effects.is_empty();
    let runs_ok = t.runs.iter().all(|r| r.style.fill.is_none() && !r.style.has_stroke() && r.inline.is_none());
    (fill_ok && runs_ok && layout.glyphs.iter().all(|g| g.image.is_none() && g.colour.is_none())).then_some(fl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_text::FontDb;

    #[test]
    fn overlap_uses_contiguous_pdf_text_groups() {
        let style = CharStyle { fill: Paint::solid(Color::BLACK), fill_opacity: 0.5, ..Default::default() };
        let t = TextObject::point(Point::ORIGIN, "H-H", style.clone());
        let layout = vectorcraft_text::layout(FontDb::global(), &t);
        let [first, middle, last] = layout.glyphs.as_slice() else { panic!("expected three glyphs") };
        let mut middle = middle.clone();
        middle.outline = Affine::translate((1000.0, 0.0)) * first.outline.clone();
        let mut last = last.clone();
        last.outline = first.outline.clone();
        let face = FontDb::global().face_by_id(first.font_id).unwrap();
        let upem = face.units_per_em();
        // `space_after`: the glyph that a tagged paragraph has a space after.
        let overlaps_with = |middle: &PositionedGlyph, space_after: Option<usize>| {
            let glyphs = [first, middle, &last].into_iter().enumerate();
            let place = SpacePlace { raise: 0.0, gap: 0.0, left: false, stretch: 1.0 };
            let spaces = space_after.map(|gi| HashMap::from([(gi, place)]));
            let all = RunGlyphs { clusters: ClusterParts::default(), spaces, ..RunGlyphs::new(&layout, 1) };
            fill_spans_overlap(&style, (glyphs, &all), &layout, &[], "H-H-\u{2010}", |_| Some(upem))
        };
        let overlaps = |middle: &PositionedGlyph| overlaps_with(middle, None);
        assert!(!overlaps(&middle), "translations keep glyphs in one text object");
        for (gi, separate) in [(0, true), (1, true), (2, false)] {
            assert_eq!(overlaps_with(&middle, Some(gi)), separate, "a space after glyph {gi}");
        }

        let mut changed = middle.clone();
        changed.xf *= Affine::rotate(0.5);
        assert!(overlaps(&changed), "a turn separates the two overlapping glyphs");

        changed = middle.clone();
        changed.font_id = first.font_id ^ 1;
        assert!(overlaps(&changed), "a font change separates glyphs even when the font returns");

        changed = middle.clone();
        changed.len = 0;
        changed.gid = face.glyph_for('-');
        assert!(overlaps(&changed), "a line-break hyphen has a text object of its own");
    }

    #[test]
    fn overlap_keeps_a_cluster_in_one_text_group() {
        let style = CharStyle { fill: Paint::solid(Color::BLACK), fill_opacity: 0.5, ..Default::default() };
        let t = TextObject::point(Point::ORIGIN, "A", style.clone());
        let mut layout = vectorcraft_text::layout(FontDb::global(), &t);
        let upem = FontDb::global().face_by_id(layout.glyphs[0].font_id).unwrap().units_per_em();
        let overlaps = |layout: &TextLayout| {
            let all = RunGlyphs::new(layout, 1);
            fill_spans_overlap(&style, (layout.glyphs.iter().enumerate(), &all), layout, &[], "A-\u{2010}", |_| Some(upem))
        };
        let step = 0.75e-6;
        let first = PositionedGlyph { xf: Affine::rotate(step), ..layout.glyphs[0].clone() };
        let last = PositionedGlyph { xf: Affine::rotate(2.0 * step), ..first.clone() };
        layout.glyphs = vec![PositionedGlyph { xf: Affine::IDENTITY, ..first.clone() }, first.clone(), last.clone()];
        assert!(overlaps(&layout), "parts turned too far apart have text objects of their own");

        layout.glyphs = vec![first, last];
        assert!(!overlaps(&layout), "a cluster that fits in one text object paints once");
    }

    #[test]
    fn small_turns_keep_a_cluster_together_or_use_replacement_text() {
        let t = TextObject::point(Point::ORIGIN, "A", CharStyle::default());
        let mut layout = vectorcraft_text::layout(FontDb::global(), &t);
        let step = 0.75e-6;
        let first = PositionedGlyph { xf: Affine::rotate(step), ..layout.glyphs[0].clone() };
        let last = PositionedGlyph { xf: Affine::rotate(2.0 * step), ..first.clone() };
        layout.glyphs = vec![first.clone(), last.clone()];
        let parts = ClusterParts::new(&layout);
        assert_eq!(parts.replacement(&last, "A"), None);
        assert!(pen_in(Affine::IDENTITY, last.xf, false).is_none());
        assert!(parts.pen_in_line((10.0, Affine::IDENTITY), (10.0 + 2e-6, last.xf), Some(&first), &last).is_some());
        assert!(parts.pen_in_line((10.0, last.xf), (10.0 + 2e-6, last.xf), None, &last).is_none());

        let start = PositionedGlyph { xf: Affine::IDENTITY, ..first.clone() };
        layout.glyphs.insert(0, start.clone());
        let parts = ClusterParts::new(&layout);
        assert!(in_one_line(&start, &first) && in_one_line(&first, &last));
        assert_eq!(parts.replacement(&last, "A"), Some("A"));
        assert!(parts.pen_in_line((10.0, start.xf), (10.0, last.xf), Some(&first), &last).is_none());
    }
}
