use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

#[cfg(test)]
use craft_geom::PathData;

use super::{Affine, Arc, BezPath, Node, Rect, Shape, TextObject, kurbo, lru};
use crate::effects::stroke_boundary;

type GlyphOutline = (Range<usize>, BezPath);
pub(crate) type GlyphPlacement = (Arc<vectorcraft_text::GlyphImage>, Affine);

#[cfg(test)]
std::thread_local! {
    static RUN_ITEM_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many items this thread has read from [`RunItems`]: those compared to find a run's, and
/// those given.
#[cfg(test)]
pub(crate) fn run_item_reads() -> usize {
    RUN_ITEM_READS.with(std::cell::Cell::get)
}

/// Parts of a text's geometry, each with the run that draws it, in the order of the runs and in
/// the layout's order within a run. A run's items are found by binary search, so drawing every run of type
/// with many runs doesn't go through all the items for each.
pub(crate) struct RunItems<T>(Vec<(usize, T)>);

impl<T> RunItems<T> {
    /// `items`, in the layout's order, each with its run.
    pub(crate) fn new(mut items: Vec<(usize, T)>) -> Self {
        items.sort_by_key(|(run, _)| *run);
        Self(items)
    }

    /// The items run `run` draws, in the layout's order; none for a run that has none.
    pub(crate) fn of(&self, run: usize) -> impl Iterator<Item = &T> {
        let from = &self.0[self.0.partition_point(|(r, _)| Self::read(*r) < run)..];
        Self::items(&from[..from.partition_point(|(r, _)| Self::read(*r) == run)])
    }

    /// The items of the entries `of`, without their runs.
    fn items(of: &[(usize, T)]) -> impl Iterator<Item = &T> {
        of.iter().map(|(run, item)| {
            Self::read(*run);
            item
        })
    }

    /// `run`, the run of an item that is being read; tests count these reads.
    fn read(run: usize) -> usize {
        #[cfg(test)]
        RUN_ITEM_READS.with(|n| n.set(n.get() + 1));
        run
    }

    /// Whether no run has an item.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every item, in the order of the runs.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        Self::items(&self.0)
    }

    /// Heap bytes of the list itself, without what its items hold.
    fn bytes(&self) -> usize {
        self.0.len() * size_of::<(usize, T)>()
    }
}

/// The whole text's glyph outlines as one path, and which of them each run draws.
pub(crate) struct TextGeom {
    pub(crate) all: BezPath,
    /// Spans of `all`'s elements drawn by each run. Outlines of runs the text doesn't have are in
    /// `all` only.
    spans: RunItems<Range<usize>>,
    /// Glyphs with several contours, indexed in `all`. A stroke may need their outside boundary.
    stroke_candidates: Vec<Range<usize>>,
    stroke_outlines: OnceLock<Vec<GlyphOutline>>,
    pub(crate) bounds: Rect,
    /// The boxes of characters whose font is missing (drawn in a substitute), and of glyphs the
    /// font lacks (drawn from a fallback font): Highlight Substituted Fonts and Highlight
    /// Substituted Glyphs.
    pub(crate) substituted_fonts: BezPath,
    pub(crate) substituted_glyphs: BezPath,
    /// Glyphs OpenType may have substituted (a ligature, or not the face's cmap glyph for their
    /// character), each with its box: what Preferences › Highlight Alternate Glyphs weighs
    /// ([`TextGeom::alternate_glyphs`]).
    pub(crate) alternate_candidates: Vec<AlternateCandidate>,
    /// The boxes of the candidates that are alternates, measured the first time the preference
    /// shows them.
    alternate_glyphs: std::sync::OnceLock<BezPath>,
    /// Inline graphics placed by the layout.
    pub(crate) inlines: Vec<vectorcraft_text::InlineGlyph>,
    /// Colour bitmap glyphs: (image, its pixels → text space).
    pub(crate) images: RunItems<GlyphPlacement>,
    /// COLR colour glyphs: their layers placed in text space.
    pub(crate) colours: RunItems<Arc<Node>>,
}

impl TextGeom {
    /// The outlines run `i` draws: the glyphs of `all` it has, in their order. Kept once rather
    /// than per run as well, which held every outline twice.
    pub(crate) fn run(&self, i: usize) -> std::borrow::Cow<'_, BezPath> {
        let els = self.all.elements();
        let mut p = BezPath::new();
        for span in self.spans.of(i) {
            if *span == (0..els.len()) {
                return std::borrow::Cow::Borrowed(&self.all);
            }
            p.extend(els.get(span.clone()).unwrap_or_default().iter().copied());
        }
        std::borrow::Cow::Owned(p)
    }

    /// Prepare the normalized outlines before charging a stroked entry to the text cache.
    pub(crate) fn stroke_outlines(&self) -> &[GlyphOutline] {
        self.stroke_outlines.get_or_init(|| {
            let elements = self.all.elements();
            self.stroke_candidates
                .iter()
                .filter_map(|range| {
                    let glyph = BezPath::from_vec(elements[range.clone()].to_vec());
                    stroke_boundary(&glyph).map(|boundary| (range.clone(), boundary))
                })
                .collect()
        })
    }

    /// Keep the actual glyph boundaries for stroke, without joining separate glyphs.
    pub(crate) fn stroke(&self, run: Option<usize>) -> Cow<'_, BezPath> {
        let elements = self.all.elements();
        let outlines = self.stroke_outlines();
        if outlines.is_empty() {
            return run.map_or(Cow::Borrowed(&self.all), |i| self.run(i));
        }
        if let Some(i) = run
            && !self.spans.of(i).any(|span| {
                outlines.get(outlines.partition_point(|(glyph, _)| glyph.end <= span.start)).is_some_and(|(glyph, _)| glyph.end <= span.end)
            })
        {
            return self.run(i);
        }
        let mut path = BezPath::new();
        let mut append = |range: Range<usize>| {
            let mut start = range.start;
            let first = outlines.partition_point(|(glyph, _)| glyph.end <= start);
            for (glyph, boundary) in outlines[first..].iter().take_while(|(glyph, _)| glyph.end <= range.end) {
                path.extend(elements[start..glyph.start].iter().copied());
                path.extend(boundary.iter());
                start = glyph.end;
            }
            path.extend(elements[start..range.end].iter().copied());
        };
        if let Some(i) = run {
            for span in self.spans.of(i) {
                append(span.clone());
            }
        } else {
            append(0..elements.len());
        }
        Cow::Owned(path)
    }

    /// The boxes of the glyphs of `t` (the text this geometry is of) that optional OpenType features
    /// chose (Preferences › Highlight Alternate Glyphs): candidates the text's required shaping
    /// alone doesn't give ([`required_shaping`]). Arabic letters joining, Indic conjuncts and the
    /// lam-alef ligature are what the script needs, not alternates. A font may file the lam-alef
    /// ligature under `liga`, which required shaping turns off, so a lam-alef cluster
    /// ([`is_lam_alef`]) is also compared with its shaping with `liga` left on: an optional feature
    /// that changes its glyph beyond that (a stylistic alternate…) is still highlighted. Measured
    /// once.
    pub(crate) fn alternate_glyphs(&self, t: &TextObject) -> &BezPath {
        self.alternate_glyphs.get_or_init(|| {
            let mut out = BezPath::new();
            if self.alternate_candidates.is_empty() {
                return out;
            }
            let required = required_shaping(t, &["-liga", "-calt"]);
            let plain = t.plain_text();
            let in_lam_alef = |c: &AlternateCandidate| plain.get(c.byte..c.byte.saturating_add(c.len)).is_some_and(is_lam_alef);
            // Laid out only when the text has a lam-alef candidate.
            let with_liga = self.alternate_candidates.iter().any(in_lam_alef).then(|| required_shaping(t, &["-calt"]));
            let gives = |map: &std::collections::HashMap<(usize, usize), Vec<(u32, u32)>>, c: &AlternateCandidate| {
                map.get(&(c.byte, c.len)).is_some_and(|glyphs| glyphs.contains(&(c.font_id, c.gid)))
            };
            for c in &self.alternate_candidates {
                let lam_alef_ligature = || in_lam_alef(c) && with_liga.as_ref().is_some_and(|m| gives(m, c));
                if !gives(&required, c) && !lam_alef_ligature() {
                    out.extend(c.cell.iter());
                }
            }
            out
        })
    }

    /// Approximate heap bytes, for the cache's budget.
    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>()
            + [&self.all, &self.substituted_fonts, &self.substituted_glyphs].into_iter().map(lru::path_bytes).sum::<usize>()
            + self.alternate_candidates.iter().map(|c| size_of::<AlternateCandidate>() + lru::path_bytes(&c.cell)).sum::<usize>()
            + self.alternate_glyphs.get().map_or(0, lru::path_bytes)
            + self.spans.bytes()
            + self.stroke_candidates.len() * size_of::<Range<usize>>()
            + self
                .stroke_outlines
                .get()
                .map_or(0, |glyphs| glyphs.iter().map(|(_, path)| size_of::<GlyphOutline>() + lru::path_bytes(path)).sum::<usize>())
            + self.inlines.len() * size_of::<vectorcraft_text::InlineGlyph>()
            + self.images.bytes()
            + self.colours.iter().map(|art| lru::node_bytes(art)).sum::<usize>()
    }
}

/// OpenType-substituted form: a ligature (several source characters → one glyph) or a glyph whose
/// id is not the face's cmap mapping for its first character (contextual / stylistic alternate).
pub(crate) fn is_opentype_alternate(nominal_gid: u32, shaped_gid: u32, cluster_chars: usize) -> bool {
    shaped_gid != 0 && (cluster_chars > 1 || shaped_gid != nominal_gid)
}

/// Whether `cluster` is a lam followed by an alef (plain, with madda, or with hamza above or below),
/// with any combining marks (Unicode general category M: the Arabic harakat, Quranic marks and
/// those of Arabic Extended-A, -B and -C) between or after them: the lam-alef ligature, which the
/// Unicode Standard's Arabic chapter treats as obligatory, not a stylistic choice. Fonts made
/// before `rlig` was common put it in `liga`, which [`required_shaping`] turns off, so
/// [`TextGeom::alternate_glyphs`] also accepts its glyph from shaping with `liga` on.
pub(crate) fn is_lam_alef(cluster: &str) -> bool {
    use unicode_general_category::{GeneralCategory as G, get_general_category};
    let is_mark = |c: &char| matches!(get_general_category(*c), G::NonspacingMark | G::SpacingMark | G::EnclosingMark);
    let mut letters = cluster.chars().filter(|c| !is_mark(c));
    matches!((letters.next(), letters.next(), letters.next()), (Some('\u{0644}'), Some('\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0627}'), None))
}

/// A glyph [`is_opentype_alternate`] marks, in its cluster of the text (`byte`, `len`), with its
/// box.
#[derive(Debug)]
pub(crate) struct AlternateCandidate {
    byte: usize,
    len: usize,
    font_id: u32,
    gid: u32,
    cell: BezPath,
}

/// The glyphs `t` is shaped to by required shaping alone, by cluster (`byte`, `len`) → `(font,
/// glyph)`: laid out again with every optional feature off (with `features` `-liga` and `-calt`:
/// standard and contextual ligatures and alternates, and the features its characters turn on:
/// stylistic sets, swashes, discretionary ligatures, figure styles…). What is left is what the
/// script needs: `ccmp`, `locl`, `rlig`, Arabic's `init`, `medi`, `fina` and `isol`, the Indic
/// and other complex scripts' required sets. With `features` `-calt` alone, standard ligatures
/// stay on (an older font's lam-alef).
fn required_shaping(t: &TextObject, features: &[&str]) -> std::collections::HashMap<(usize, usize), Vec<(u32, u32)>> {
    let mut plain = t.clone();
    for run in &mut plain.runs {
        run.style.features = features.iter().map(|f| (*f).into()).collect();
    }
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &plain);
    let mut glyphs: std::collections::HashMap<(usize, usize), Vec<(u32, u32)>> = std::collections::HashMap::new();
    for g in &layout.glyphs {
        glyphs.entry((g.byte, g.len)).or_default().push((g.font_id, g.gid));
    }
    glyphs
}

pub(crate) fn text_geom(t: &TextObject) -> TextGeom {
    text_geom_snapped(t, None)
}

/// The glyph outlines of `t` in document space with the glyphs on whole pixels, as
/// [`text_geom_snapped`] puts them for `snap`. `None` when no glyph moves.
pub(crate) fn snapped_outline(t: &TextObject, snap: Affine) -> Option<BezPath> {
    let mut layout = vectorcraft_text::shared_layout(t).unwrap_or_else(|| Arc::new(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)));
    if !Arc::make_mut(&mut layout).snap_to_pixels(snap) {
        return None;
    }
    let mut outline = layout.to_bezpath();
    outline.apply_affine(t.xf);
    Some(outline)
}

/// Glyph geometry of `t`; `snap` (text space → device pixels) puts the glyphs on whole pixels.
pub(crate) fn text_geom_snapped(t: &TextObject, snap: Option<Affine>) -> TextGeom {
    let db = vectorcraft_text::FontDb::global();
    let mut layout = vectorcraft_text::shared_layout(t)
        .unwrap_or_else(|| Arc::new(vectorcraft_text::take_kept_layout(t).unwrap_or_else(|| vectorcraft_text::layout(db, t))));
    if let Some(xf) = snap {
        // A shared layout is copied first: the Type tool reads it unsnapped.
        Arc::make_mut(&mut layout).snap_to_pixels(xf);
    }
    laid_out_geom(t, &layout)
}

/// Glyph geometry of `t` as `layout`, made of `t` with the global font database, places its glyphs.
pub(crate) fn laid_out_geom(t: &TextObject, layout: &vectorcraft_text::TextLayout) -> TextGeom {
    let db = vectorcraft_text::FontDb::global();
    let mut all = BezPath::new();
    let mut spans: Vec<(usize, Range<usize>)> = vec![];
    let mut stroke_candidates = Vec::new();
    // Append `outline` to `all`, drawn by `run` when the text has that run.
    let mut push = |all: &mut BezPath, run: usize, outline: &BezPath| {
        let start = all.elements().len();
        all.extend(outline.iter());
        let end = all.elements().len();
        if outline.iter().filter(|element| matches!(element, kurbo::PathEl::MoveTo(_))).nth(1).is_some() {
            stroke_candidates.push(start..end);
        }
        if run >= t.runs.len() || start == end {
            return;
        }
        match spans.last_mut() {
            Some((r, span)) if *r == run && span.end == start => span.end = end,
            _ => spans.push((run, start..end)),
        }
    };
    // Per run: is its family missing, and the face its glyphs should come from. A run drawn in a
    // font its file carried isn't substituted: its glyphs come from that font.
    let file = db.file_faces(t);
    let faces: Vec<(bool, Option<u32>)> = t
        .runs
        .iter()
        .enumerate()
        .map(|(i, r)| match (file.get(i).and_then(Option::as_ref), db.resolve(&r.style.font_family, &r.style.font_style)) {
            (Some(f), _) => (false, Some(f.id())),
            // The version the type names, when it's installed (see `FontDb::face_version`), at its
            // Variable Font settings (see `FontDb::style_face`).
            (None, Some((f, m))) => {
                let face = db.style_face(&r.style).unwrap_or(f);
                (m == vectorcraft_text::FontMatch::Missing, Some(face.id()))
            }
            (None, None) => (true, None),
        })
        .collect();
    let (mut substituted_fonts, mut substituted_glyphs, mut alternate_candidates) = (BezPath::new(), BezPath::new(), vec![]);
    let plain = t.plain_text();
    let (mut images, mut colours) = (vec![], vec![]);
    // Glyphs before the start of an open path draw nothing and have no highlight cells.
    for g in layout.glyphs.iter().filter(|g| !g.off_path) {
        push(&mut all, g.run, &g.outline);
        if let Some((image, xf)) = g.placed_image() {
            images.push((g.run, (image.clone(), xf)));
        }
        if let Some(art) = g.placed_colour(Affine::IDENTITY) {
            colours.push((g.run, Arc::new(art)));
        }
        let Some(&(mut missing, mut face)) = faces.get(g.run) else { continue };
        // Type in a composite font: each character's face is its class's part's.
        if let Some(r) = t.runs.get(g.run)
            && let Some(c) = plain.get(g.byte..).and_then(|s| s.chars().next())
            && let Some((m, f)) = db.composite_face(&r.style.font_family, c)
        {
            (missing, face) = (m, Some(f));
        }
        let Some(line) = layout.lines.get(g.line) else { continue };
        let mut cell = Rect::new(g.origin.x, g.origin.y - line.ascent, g.origin.x + g.advance, g.origin.y + line.descent).to_path(0.1);
        cell.apply_affine(Affine::rotate_about(g.angle, g.origin));
        if missing {
            substituted_fonts.extend(cell.iter());
            continue;
        }
        if face.is_some_and(|f| f != g.font_id) {
            substituted_glyphs.extend(cell.iter());
            continue;
        }
        // Same face: OpenType may have swapped the glyph (liga, calt, …).
        let Some(cluster) = plain.get(g.byte..g.byte.saturating_add(g.len)) else { continue };
        let cluster_chars = cluster.chars().count();
        let Some(first) = cluster.chars().next() else { continue };
        let nominal = db.face_by_id(g.font_id).map(|f| f.glyph_for(first)).unwrap_or(0);
        if is_opentype_alternate(nominal, g.gid, cluster_chars) {
            alternate_candidates.push(AlternateCandidate { byte: g.byte, len: g.len, font_id: g.font_id, gid: g.gid, cell });
        }
    }
    // Ruby (furigana) glyphs: painted with their base text's run.
    for g in &layout.ruby {
        push(&mut all, g.run, &g.outline);
    }
    // Underline and strikethrough bars, painted as their run's type is (#847).
    for (run, bar) in vectorcraft_text::decorations(layout, db, t) {
        push(&mut all, run, &bar);
    }
    TextGeom {
        all,
        spans: RunItems::new(spans),
        stroke_candidates,
        stroke_outlines: OnceLock::new(),
        bounds: layout.bounds,
        substituted_fonts,
        substituted_glyphs,
        alternate_candidates,
        alternate_glyphs: std::sync::OnceLock::new(),
        inlines: layout.inlines.clone(),
        images: RunItems::new(images),
        colours: RunItems::new(colours),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(rects: [(Rect, bool); 3]) -> BezPath {
        let mut path = PathData::default();
        for (rect, reverse) in rects {
            let mut part = PathData::from_bezpath(&rect.to_path(0.1));
            if reverse {
                part.reverse();
            }
            path.subpaths.extend(part.subpaths);
        }
        path.to_bezpath()
    }

    /// A run's items are found where they come out of the runs' order and between those of others.
    #[test]
    fn a_runs_items_are_found_in_the_layouts_order() {
        let items = RunItems::new(vec![(2, 'a'), (0, 'b'), (2, 'c'), (5, 'd'), (0, 'e')]);
        let of = |run| items.of(run).copied().collect::<String>();
        assert_eq!([0, 2, 5].map(of), ["be", "ac", "d"]);
        assert_eq!([1, 6].map(of), ["", ""], "runs with no items, between others and past the last");
        assert_eq!(items.iter().collect::<String>(), "beacd", "all of them, run by run");
    }

    #[test]
    fn equal_signed_area_does_not_keep_interior_edges() {
        let original =
            glyph([(Rect::new(0.0, 0.0, 20.0, 20.0), false), (Rect::new(10.0, 0.0, 30.0, 20.0), false), (Rect::new(10.0, 0.0, 20.0, 20.0), true)]);
        let boundary = stroke_boundary(&original).expect("overlapping contours have a visible exterior");
        assert!((boundary.area().abs() - original.area().abs()).abs() < 1e-6);
        assert_eq!(PathData::from_bezpath(&boundary).subpaths.len(), 1);
        assert_eq!(boundary.bounding_box(), original.bounding_box());
    }

    #[test]
    fn stroke_boundary_keeps_counters_and_skips_separated_components() {
        let outer = (Rect::new(0.0, 0.0, 20.0, 20.0), false);
        let counter = (Rect::new(2.0, 4.0, 6.0, 12.0), true);
        let disjoint = glyph([outer, (Rect::new(25.0, 0.0, 30.0, 20.0), false), counter]);
        assert!(stroke_boundary(&disjoint).is_none());

        let overlapping = glyph([outer, (Rect::new(10.0, 0.0, 30.0, 20.0), false), counter]);
        let boundary = stroke_boundary(&overlapping).expect("the two exterior contours overlap");
        assert_eq!(PathData::from_bezpath(&boundary).subpaths.len(), 2);
        assert_eq!(boundary.winding(kurbo::Point::new(4.0, 8.0)), 0, "the counter stays open");
        assert_ne!(boundary.winding(kurbo::Point::new(15.0, 8.0)), 0, "the overlap stays filled");
    }

    #[test]
    fn stroke_boundary_keeps_contours_that_enclose_nothing() {
        let mut original =
            glyph([(Rect::new(0.0, 0.0, 20.0, 20.0), false), (Rect::new(10.0, 0.0, 30.0, 20.0), false), (Rect::new(40.0, 0.0, 50.0, 20.0), false)]);
        let (dot, inner) = ((15.0, 30.0), (15.0, 10.0));
        let segment = [(0.0, 40.0), (30.0, 40.0)];
        let horizontal = [(40.0, 40.0), (50.0, 40.0), (60.0, 40.0)];
        let diagonal = [(40.0, 50.0), (40.0, 50.0), (50.0, 55.0), (60.0, 60.0)];
        for point in [dot, inner] {
            original.move_to(point);
            original.close_path();
        }
        for line in [segment.as_slice(), horizontal.as_slice(), diagonal.as_slice()] {
            original.move_to(line[0]);
            for &point in &line[1..] {
                original.line_to(point);
            }
            original.close_path();
        }
        let boundary = PathData::from_bezpath(&stroke_boundary(&original).expect("the first two contours overlap"));
        let points: Vec<Vec<_>> = boundary.subpaths.iter().map(|part| part.anchors.iter().map(|a| (a.p.x, a.p.y)).collect()).collect();
        assert_eq!(points.len(), 7, "the outside of two contours, the third contour, two points and three lines: {points:?}");
        assert_eq!(points[2..], [vec![dot], vec![inner], segment.to_vec(), horizontal.to_vec(), diagonal.to_vec()]);
        assert_eq!(boundary.subpaths.iter().filter(|part| part.closed).count(), 7, "every contour is closed");
    }
}
