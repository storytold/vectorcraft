//! Strokes under a matrix that stretches. The matrix applies to the line as well as to the path
//! (ISO 32000-1, 8.4.3.2), so the line is wider in one direction than in another: it is drawn as
//! its outline, filled, unless a stroke of one weight draws the same
//! ([`vectorcraft_doc::stroke_geometry::stretched`]).

use vectorcraft_doc::stroke_geometry::stretched::{FileLine, LINE_OUTLINE, MAX_OUTLINE, MEAN_WEIGHTS, stretch};

use super::state::{Builder, line_cap, mean_scale, stroke_layer};
use super::{Affine, Appearance, AppearanceItem, Arc, BezPath, BlendMode, FillLayer, Node, Paint, PathData, StrokeLayer, StrokeProps};
use crate::import_text::outlines_glyph;

/// How many objects back the type a line may belong to is looked for.
const MAX_LINES_BACK: usize = 1024;

/// What draws a line of the file.
pub(super) enum DrawnLine {
    /// A stroke whose weight and dashes are so many times larger than the file's.
    Stroke((f64, f64)),
    /// The outline of the line, to be filled by the non-zero rule.
    Outline(BezPath),
    /// The line paints nothing: it lies in a gap of its dashes, or has no length.
    Nothing,
}

/// Do glyphs drawn under the matrices `a` and `b` share a path: scaled alike and, when they are
/// `stroked`, their lines stretched alike too?
pub(super) fn same_ctm(a: Affine, b: Affine, stroked: bool) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 1e-9;
    let lines_alike = || {
        let same = a.as_coeffs().iter().zip(b.as_coeffs()).take(4).all(|(x, y)| near(*x, y));
        same || (stretch(a).is_none() && stretch(b).is_none())
    };
    near(mean_scale(a), mean_scale(b)) && (!stroked || lines_alike())
}

impl Builder<'_> {
    /// The line `p` draws under the matrix `ctm`.
    fn file_line(&self, ctm: Affine, p: &StrokeProps) -> FileLine {
        FileLine {
            xf: ctm,
            width: f64::from(p.line_width),
            cap: line_cap(p.line_cap),
            dashed: !p.dash_array.is_empty(),
            enlarged: self.art_size.enlarged,
        }
    }

    /// Does the matrix `ctm` stretch the line `p` along `bp` (document space) so that no stroke has
    /// its weight? A stroke of the mean weight then stands for a line too thin to outline.
    pub(super) fn has_uneven_weight(&self, bp: &BezPath, ctm: Affine, p: &StrokeProps) -> bool {
        let line = self.file_line(ctm, p);
        let mean = (line.mean(), line.mean());
        line.has_uneven_edges() && line.one_weight(bp).is_none_or(|scales| scales == mean)
    }

    /// What draws the line `p` along `bp` (document space) under the matrix `ctm`. With
    /// [`line_outlines`](Self::line_outlines) off, and when the outline would be too large (with a
    /// note), a line no stroke of one weight draws is a stroke of the mean weight.
    pub(super) fn draw_line(&mut self, bp: &BezPath, ctm: Affine, p: &StrokeProps) -> DrawnLine {
        let line = self.file_line(ctm, p);
        self.art_size.sized |= line.stretch().is_some();
        if let Some(scales) = line.one_weight(bp) {
            return DrawnLine::Stroke(scales);
        }
        if self.line_outlines {
            match self.stretched_outline(bp, &line, p) {
                Ok(drawn) => return drawn,
                Err(note) => self.warn(note),
            }
        }
        DrawnLine::Stroke((line.mean(), line.mean()))
    }

    /// Draws the line as an outline, or gives the reason to use the mean weight.
    fn stretched_outline(&mut self, bp: &BezPath, line: &FileLine, p: &StrokeProps) -> Result<DrawnLine, &'static str> {
        self.outlines_fit(0)?;
        let k = line.outline_scale();
        if !line.width.is_finite() {
            return Err(MEAN_WEIGHTS);
        }
        let (outline, work) = line.outline(bp, stroke_layer(Paint::None, 1.0, p, (k, k), false), true).ok_or(MEAN_WEIGHTS)?;
        let points = outline.elements().len();
        let fits = self.outlines_fit(points);
        // All that was done for it counts, so lines that paint nothing reach the limit too.
        self.outlined = self.outlined.saturating_add(work);
        fits?;
        match points {
            0 => Ok(DrawnLine::Nothing),
            points if points < MAX_OUTLINE => Ok(DrawnLine::Outline(outline)),
            _ => Err(MEAN_WEIGHTS),
        }
    }

    /// The path that draws the line `p` along `bp` (document space) under the matrix `ctm`, with
    /// its paint, opacity and overprint: stroked, or filled when it is the line's outline. `None`
    /// when the line paints nothing.
    pub(super) fn line_node(&mut self, bp: &BezPath, ctm: Affine, p: &StrokeProps, look: (Paint, f32, bool)) -> Option<Node> {
        let drawn = self.draw_line(bp, ctm, p);
        let (paint, opacity, overprint) = look;
        let mean = mean_scale(ctm);
        let scales = if let DrawnLine::Stroke(scales) = &drawn { *scales } else { (mean, mean) };
        let mut st = stroke_layer(paint, opacity, p, scales, self.strokes_in_range);
        st.overprint = overprint;
        match drawn {
            DrawnLine::Stroke(_) => {
                let ap = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
                Some(Node::path(self.id(), PathData::from_bezpath(bp), ap))
            }
            DrawnLine::Outline(outline) => Some(self.line_outline(&outline, Some(bp.clone()), st)),
            DrawnLine::Nothing => None,
        }
    }

    /// `outline`, the outline of the line `st` (its stroke of the mean weight), as a filled path.
    /// `along`: the path the line goes along, by which the line is measured, when a stroke of the
    /// mean weight may stand for it on the page's type.
    pub(super) fn line_outline(&mut self, outline: &BezPath, along: Option<BezPath>, st: StrokeLayer) -> Node {
        let mut fill = FillLayer::new(st.paint.stroke_as_fill());
        (fill.opacity, fill.overprint) = (st.opacity, st.overprint);
        let ap = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
        let mut n = Node::path(self.id(), PathData::from_bezpath(outline), ap);
        n.name = Some(LINE_OUTLINE.into());
        if let Some(along) = along {
            self.outlined_lines.insert(n.id, (along, st));
        }
        n
    }

    /// A line that paints nothing along the path `along`, on a glyph: as an outline without points,
    /// so that the type still finds a stroke for each glyph. The import leaves out those no type
    /// takes.
    pub(super) fn unpainted_line(&mut self, along: BezPath, st: StrokeLayer) -> Node {
        self.line_outline(&BezPath::new(), Some(along), st)
    }

    /// Keeps the line `st` in `blend` along the path `along`, drawn next, which paints nothing, if `along`
    /// follows a glyph ([`Self::unpainted_line`]). Its points took `charged` objects, which are free again
    /// otherwise, and still have to take `due`.
    pub(super) fn push_unpainted_line(&mut self, along: BezPath, st: StrokeLayer, blend: BlendMode, (charged, due): (usize, usize)) {
        if !self.follows_glyph(&along) {
            self.give_back(charged);
        } else if self.charge(due) {
            let mut n = self.unpainted_line(along, st);
            n.blend = blend;
            self.push_node(n);
        }
    }

    /// Is nothing in `nodes` but lines that paint nothing ([`Self::unpainted_line`]), whose type is
    /// gone?
    pub(super) fn only_unpainted_lines(&self, nodes: &[Arc<Node>]) -> bool {
        nodes.iter().all(|n| self.outlined_lines.contains_key(&n.id) && n.geometric_bounds().is_none())
    }

    /// Is the path `along`, drawn next, the outline of a glyph of the type before it, whose glyphs
    /// before that one are each followed by their line?
    pub(super) fn follows_glyph(&self, along: &BezPath) -> bool {
        if self.mask.is_some() {
            return false;
        }
        let Some(frame) = self.stack.last() else { return false };
        for (i, n) in frame.children.iter().rev().take(MAX_LINES_BACK).enumerate() {
            if let Some(facts) = self.lines.get(&n.id) {
                return facts.ink.get(i).zip(facts.ink_areas.get(i)).is_some_and(|(ink, area)| outlines_glyph(along, *ink, area));
            }
            if !self.outlined_lines.contains_key(&n.id) && !matches!(n.appearance.items.as_slice(), [AppearanceItem::Stroke(_)]) {
                return false;
            }
        }
        false
    }
}
