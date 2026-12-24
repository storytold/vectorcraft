use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Affine, CharStyle, Paint, ParaStyle, Point, RubySpan, TextObject, TextRun, TextStyleScale};

/// A copied range of type: its styled runs with the paragraph attributes and the ruby they had.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypeFragment {
    pub runs: Vec<TextRun>,
    /// The attributes of each paragraph the runs' text has, one per paragraph; empty for runs
    /// copied without any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paras: Vec<ParaStyle>,
    /// The ruby over the text, in bytes of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ruby: Vec<RubySpan>,
}

impl TypeFragment {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// Add `next`, the range copied from the next frame of the same threaded story. When the text
    /// so far does not end its paragraph, that paragraph goes on in `next`'s first one and keeps
    /// its own attributes. Invalid ruby ranges in `next` are dropped.
    pub fn append(&mut self, next: Self) {
        let len: usize = self.runs.iter().map(|r| r.text.len()).sum();
        let starts_paragraph = self.runs.iter().rev().find(|r| !r.text.is_empty()).is_none_or(|r| r.text.ends_with('\n'));
        if starts_paragraph {
            self.paras.pop();
            self.paras.extend(next.paras);
        } else {
            self.paras.extend(next.paras.into_iter().skip(1));
        }
        let next_len: usize = next.runs.iter().map(|r| r.text.len()).sum();
        self.ruby.extend(next.ruby.into_iter().filter(|r| r.start < r.end && r.end <= next_len).map(|r| RubySpan {
            start: r.start + len,
            end: r.end + len,
            ..r
        }));
        self.runs.extend(next.runs);
    }

    /// The fragment with its sizes, pattern tiles, placed gradients, indents, spacing and
    /// tab stops multiplied by `scale`; `None` when a size can't be represented. Stroke weights,
    /// dashes and contour distances take `stroke_scale`. `vertical`: the lines run top to bottom.
    fn scaled(mut self, scale: TextStyleScale, stroke_scale: f64, vertical: bool) -> Option<Self> {
        if scale == (TextStyleScale { points: 1.0, horizontal: 1.0 }) && stroke_scale == 1.0 {
            return Some(self);
        }
        let near = round_drawn_length;
        let near_placement = |v| round_near(v, 16.0 * f64::EPSILON);
        let across = scale.points * scale.horizontal;
        let paint_scale = Affine::scale_non_uniform(across, scale.points);
        for run in &mut self.runs {
            let mut st = TextObject::scaled_char_style(&run.style, scale)?;
            st.stroke_width = near(st.stroke_width * stroke_scale);
            if let Some(d) = &mut st.stroke_dash {
                d.scale(stroke_scale);
                for v in d.pattern.iter_mut().chain([&mut d.offset]) {
                    *v = near(*v);
                }
            }
            if paint_scale != Affine::IDENTITY {
                st.transform_placed_paints(paint_scale);
            }
            for paint in [&mut st.fill, &mut st.stroke] {
                if paint_scale != Affine::IDENTITY {
                    map_placement(paint, near_placement);
                }
                if let Paint::Gradient(g) = paint
                    && let Some(mut contour) = g.contour()
                {
                    contour.distance = near(contour.distance * stroke_scale);
                    g.contour = Some(contour);
                }
            }
            st.leading = st.leading.map(near);
            for v in [&mut st.size, &mut st.baseline_shift, &mut st.tcy_up_down, &mut st.tcy_left_right, &mut st.warichu_gap, &mut st.h_scale] {
                *v = near(*v);
            }
            run.style = st;
            if let Some(inline) = &mut run.inline {
                inline.baseline_shift = near(inline.baseline_shift * scale.points);
            }
        }
        let (along, between) = if vertical { (scale.points, across) } else { (across, scale.points) };
        for para in &mut self.paras {
            let level = para.list.map_or(0.0, |l| l.level_indent());
            // Round the effective distance before removing the retained list contribution.
            // An across-line-only scale must leave the stored indent exactly as it was.
            if along != 1.0 {
                para.left_indent = near((para.left_indent + level) * along) - level;
            }
            let interval = near(para.tab_interval() * along);
            para.default_tab_interval = (interval != super::DEFAULT_TAB_INTERVAL).then_some(interval);
            for v in [&mut para.right_indent, &mut para.first_line_indent, &mut para.hyphenation.zone] {
                *v = near(*v * along);
            }
            for v in [&mut para.space_before, &mut para.space_after] {
                *v = near(*v * between);
            }
            for tab in &mut para.tabs {
                tab.position = near(tab.position * along);
            }
        }
        Some(self)
    }
}

/// `v` rounded to a millionth when that moves it by `tolerance` of it at most: this removes ordinary
/// rounding noise and nothing else.
fn round_near(v: f64, tolerance: f64) -> f64 {
    let rounded = if v.abs() < 1e9 { (v * 1e6).round() / 1e6 } else { v };
    if (rounded - v).abs() <= v.abs() * tolerance { rounded } else { v }
}

/// A length multiplied by the scale of its type, without the noise of the multiplication: 0.1 pt
/// at 150% is 0.15.
pub fn round_drawn_length(v: f64) -> f64 {
    round_near(v, 1e-9)
}

/// Put every number that places `paint` (a pattern's matrix, a placed gradient's geometry and
/// freeform points) through the rounding `f`. Far from the origin `f` could put points that are
/// very close together on one point, so a gradient's geometry stays as it is when `f` would move a
/// point by more than a millionth of the gradient's length, and freeform points stay as they are
/// when `f` would merge two of them.
fn map_placement(paint: &mut Paint, f: impl Fn(f64) -> f64) {
    let point = |p: Point| Point::new(f(p.x), f(p.y));
    match paint {
        Paint::Pattern { xf, .. } => *xf = Affine::new(xf.as_coeffs().map(&f)),
        Paint::Gradient(g) => {
            if let Some(geom) = &mut g.geom {
                let length = geom.start.distance(geom.end);
                let negligible = |p: Point| length == 0.0 || point(p).distance(p) <= length * 1e-6;
                if [Some(geom.start), Some(geom.end), geom.focal].into_iter().flatten().all(negligible) {
                    geom.start = point(geom.start);
                    geom.end = point(geom.end);
                    geom.focal = geom.focal.map(point);
                }
                geom.aspect = f(geom.aspect);
            }
            if let Some(freeform) = &mut g.freeform {
                let bits = |p: Point| (p.x.to_bits(), p.y.to_bits());
                let stored: HashSet<_> = freeform.points.iter().map(|p| bits(p.at)).collect();
                let rounded: HashSet<_> = freeform.points.iter().map(|p| bits(point(p.at))).collect();
                if rounded.len() == stored.len() {
                    freeform.map_points(point);
                }
            }
        }
        Paint::None | Paint::Solid { .. } => {}
    }
}

/// Match copied attributes to their own indices, starting at `from` and wrapping to the start.
/// Advance past each match so consecutive equal attributes can restore distinct stored values.
fn matching_indices<T: Serialize + PartialEq>(own: impl Iterator<Item = T>, copied: impl Iterator<Item = T>, mut from: usize) -> Vec<Option<usize>> {
    let own: Vec<_> = own.collect();
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, item) in own.iter().enumerate() {
        if let Ok(key) = serde_json::to_string(item) {
            index.entry(key).or_default().push(i);
        }
    }
    copied
        .map(|item| {
            let key = serde_json::to_string(&item).ok()?;
            let indices = index.get(&key)?;
            let partition = indices.partition_point(|&i| i < from);
            let i = indices.iter().skip(partition).chain(indices.iter().take(partition)).copied().find(|&i| own.get(i) == Some(&item))?;
            from = i + 1;
            Some(i)
        })
        .collect()
}

impl TextObject {
    /// The square root of the absolute determinant, with orthogonal axes kept exact. It is exactly 1
    /// within 1e-9 of it, as in [`crate::Scaling::factor`]: a shear leaves the lengths as they are.
    fn fragment_stroke_scale(&self, scale: TextStyleScale) -> f64 {
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        let (sx, sy) = (a.hypot(b), c.hypot(d));
        let determinant = ((a / sx) * (d / sy) - (b / sx) * (c / sy)).abs();
        let angle_factor = if (determinant - 1.0).abs() <= 1e-12 { 1.0 } else { determinant.sqrt() };
        let k = scale.points * scale.horizontal.sqrt() * angle_factor;
        if (k - 1.0).abs() <= 1e-9 { 1.0 } else { k }
    }

    /// Document points per text-space point of the character strokes, which
    /// [`Self::fragment_to_document`] multiplies them by: the square root of the transform's
    /// absolute determinant. `None` when [`Self::style_scale`] is.
    pub fn stroke_scale(&self) -> Option<f64> {
        self.style_scale().map(|s| self.fragment_stroke_scale(s))
    }

    /// `f`, copied from this object, at the size it has in the document: the object's scale is
    /// taken into its character dimensions, strokes and paints, paragraph distances and inline
    /// offsets.
    pub fn fragment_to_document(&self, f: TypeFragment) -> TypeFragment {
        self.style_scale().and_then(|s| f.clone().scaled(s, self.fragment_stroke_scale(s), self.vertical)).unwrap_or(f)
    }

    /// `f`, at its size in the document, as this object stores it: it then shows at that size
    /// through the object's scale. Runs and paragraphs that have the attributes of the object's own
    /// at that size get the object's own, so type copied from it comes back with equal attributes.
    pub fn fragment_from_document(&self, f: TypeFragment) -> TypeFragment {
        self.fragment_from_document_at(f, 0)
    }

    /// As [`Self::fragment_from_document`], preferring matching attributes at or after byte `at`.
    pub fn fragment_from_document_at(&self, f: TypeFragment, at: usize) -> TypeFragment {
        let mut f = match self.style_scale().map(|s| (s, self.fragment_stroke_scale(s))) {
            Some((s, stroke_scale)) if s != (TextStyleScale { points: 1.0, horizontal: 1.0 }) || stroke_scale != 1.0 => {
                let inverse = TextStyleScale { points: 1.0 / s.points, horizontal: 1.0 / s.horizontal };
                let mut stored = f.clone().scaled(inverse, 1.0 / stroke_scale, self.vertical).unwrap_or_else(|| f.clone());
                self.restore_own_attributes(&f, &mut stored, s, at);
                stored
            }
            _ => f,
        };
        // Clipboard distances are in document units. Only destination-local values have the
        // storage limits, including an identity-scaled destination.
        for run in &mut f.runs {
            run.style.keep_dimensions_in_range();
        }
        for para in &mut f.paras {
            para.keep_spacing_in_range();
        }
        f
    }

    /// Give each run and paragraph of `stored` the attributes of this object's own run or paragraph
    /// that `copied` shows at the object's `scale`. Dividing by the scale cannot give them back
    /// exactly: products round, an unset contour distance becomes a set one, and an uneven scale
    /// moves some gradients to the nearest placement.
    fn restore_own_attributes(&self, copied: &TypeFragment, stored: &mut TypeFragment, scale: TextStyleScale, at: usize) {
        let own = TypeFragment { runs: self.runs.clone(), paras: self.paragraph_styles(), ruby: vec![] };
        let Some(shown) = own.clone().scaled(scale, self.fragment_stroke_scale(scale), self.vertical) else { return };
        let mut remaining = at;
        let mut run_from = 0;
        let mut para_from = 0;
        for run in &own.runs {
            para_from += run.text.bytes().take(remaining).filter(|&b| b == b'\n').count();
            if remaining < run.text.len() {
                break;
            }
            remaining -= run.text.len();
            run_from += 1;
        }
        // A glyph choice belongs to the first character of a run, so match the other attributes.
        let without_glyph = |style: &CharStyle| CharStyle { glyph_alternate: None, ..style.clone() };
        let matches = matching_indices(
            shown.runs.iter().map(|r| (without_glyph(&r.style), &r.inline)),
            copied.runs.iter().map(|r| (without_glyph(&r.style), &r.inline)),
            run_from,
        );
        for (run, matched) in stored.runs.iter_mut().zip(matches) {
            if let Some(r) = matched.and_then(|i| own.runs.get(i)) {
                run.style = CharStyle { glyph_alternate: run.style.glyph_alternate.take(), ..r.style.clone() };
                if run.inline.is_some() {
                    run.inline.clone_from(&r.inline);
                }
            }
        }
        let matches = matching_indices(shown.paras.iter(), copied.paras.iter(), para_from);
        for (para, matched) in stored.paras.iter_mut().zip(matches) {
            if let Some(p) = matched.and_then(|i| own.paras.get(i)) {
                para.clone_from(p);
            }
        }
    }
}
