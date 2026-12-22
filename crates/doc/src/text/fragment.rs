use serde::{Deserialize, Serialize};

use super::object::transform_placed_paint;
use super::{Affine, Paint, ParaStyle, RubySpan, TextObject, TextRun, TextStyleScale};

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

    /// The fragment with its sizes, strokes, pattern tiles, placed gradients, indents, spacing and
    /// tab stops multiplied by `scale`; `None` when a size can't be represented. Stroke weights,
    /// dashes and contour distances take the mean of an uneven scale. `vertical`: the lines run top
    /// to bottom.
    fn scaled(mut self, scale: TextStyleScale, vertical: bool) -> Option<Self> {
        if scale == (TextStyleScale { points: 1.0, horizontal: 1.0 }) {
            return Some(self);
        }
        // Remove ordinary rounding noise only when it is negligible relative to the dimension.
        let near = |v: f64| {
            let rounded = if v.abs() < 1e9 { (v * 1e6).round() / 1e6 } else { v };
            if (rounded - v).abs() <= v.abs() * 1e-9 { rounded } else { v }
        };
        let across = scale.points * scale.horizontal;
        let paint_scale = Affine::scale_non_uniform(across, scale.points);
        // The mean of the two scales, written so that an even scale stays exact.
        let mean = scale.points * scale.horizontal.sqrt();
        for run in &mut self.runs {
            let mut st = TextObject::scaled_char_style(&run.style, scale)?;
            st.stroke_width = near(st.stroke_width * mean);
            if let Some(d) = &mut st.stroke_dash {
                d.scale(mean);
            }
            for paint in [&mut st.fill, &mut st.stroke] {
                transform_placed_paint(paint, paint_scale);
                if let Paint::Gradient(g) = paint
                    && let Some(mut contour) = g.contour()
                {
                    contour.distance = near(contour.distance * mean);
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

impl TextObject {
    /// `f`, copied from this object, at the size it has in the document: the object's scale is
    /// taken into its character dimensions, strokes and paints, paragraph distances and inline
    /// offsets.
    pub fn fragment_to_document(&self, f: TypeFragment) -> TypeFragment {
        self.style_scale().and_then(|s| f.clone().scaled(s, self.vertical)).unwrap_or(f)
    }

    /// `f`, at its size in the document, as this object stores it: it then shows at that size
    /// through the object's scale.
    pub fn fragment_from_document(&self, f: TypeFragment) -> TypeFragment {
        let mut f = self
            .style_scale()
            .map(|s| TextStyleScale { points: 1.0 / s.points, horizontal: 1.0 / s.horizontal })
            .and_then(|s| f.clone().scaled(s, self.vertical))
            .unwrap_or(f);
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
}
