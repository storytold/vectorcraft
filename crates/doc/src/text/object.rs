use super::area::{AreaOptions, PathAlign, PathEffect};
use super::char_style::CharStyle;
use super::file_fonts::{FileFont, MAX_FILE_FONTS, text_hash};
use super::fragment::round_drawn_length;
use super::para_style::{JustificationOptions, ParaStyle};
use super::runs::{RubySpan, TextKind, TextRun, TypeAntiAlias, move_anchors, reverse_from_end};
use super::tabs_lists::{ListCounts, ParaList};
use super::{Affine, Paint, PathData, Point, PolytonicEnds, Rect, TextObject, TextStyleScale, Vec2};
use crate::appearance::stroke_paint_bounds;
use vectorcraft_color::GradientKind;

impl TextObject {
    /// None for collapsed or unrepresentable transforms, whose type dimensions cannot
    /// be edited by compensating the stored attributes.
    pub fn style_scale(&self) -> Option<TextStyleScale> {
        let [a, b, c, d, e, f] = self.xf.as_coeffs();
        if ![a, b, c, d, e, f].iter().all(|v| v.is_finite()) {
            return None;
        }
        let (sx, sy) = (a.hypot(b), c.hypot(d));
        let determinant = (a / sx) * (d / sy) - (b / sx) * (c / sy);
        let horizontal = sx / sy;
        if !sy.is_finite() || sy <= 0.0 || !horizontal.is_finite() || horizontal <= 0.0 || !determinant.is_finite() || determinant.abs() <= 1e-12 {
            return None;
        }
        // Avoid a pure rotation turning otherwise identical fields into mixed values.
        let unit = |v: f64| if (v - 1.0).abs() <= 1e-12 { 1.0 } else { v };
        Some(TextStyleScale { points: unit(sy), horizontal: unit(horizontal) })
    }

    /// Character attributes as presented by controls (stored runs stay local for layout
    /// and rich-text clipboard operations). Explicit vertical character scale stays separate.
    pub fn effective_char_style(&self, style: &CharStyle) -> Option<CharStyle> {
        Self::scaled_char_style(style, self.style_scale()?)
    }

    /// `style` with `scale` taken into its attributes ([`Self::effective_char_style`]).
    pub(super) fn scaled_char_style(style: &CharStyle, scale: TextStyleScale) -> Option<CharStyle> {
        let mut style = style.clone();
        style.size *= scale.points;
        style.leading = style.leading.map(|v| v * scale.points);
        style.baseline_shift *= scale.points;
        style.tcy_up_down *= scale.points;
        style.tcy_left_right *= scale.points;
        style.warichu_gap *= scale.points;
        style.h_scale *= scale.horizontal;
        if ![
            style.size,
            style.leading.unwrap_or(0.0),
            style.baseline_shift,
            style.tcy_up_down,
            style.tcy_left_right,
            style.warichu_gap,
            style.h_scale,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return None;
        }
        Some(style)
    }

    /// Bakes the object's scale ([`style_scale`]) into character attributes, the lengths of its
    /// paragraphs and its area or path options, and removes that scale from `xf`, so panels show
    /// document-point sizes without a separate transform factor.
    /// Whole-point advances keep the width they are drawn at ([`Self::whole_width`]).
    /// Returns `false` when there is nothing to bake (identity scale or an unrepresentable
    /// transform or contour distance). Pattern tiles, placed gradients and strokes on characters
    /// keep the size they are drawn at. Type with characters that no Horizontal Scale draws as the
    /// stretch does (`CharStyle::takes_stretch`) keeps an uneven stretch in `xf`.
    ///
    /// Vertical type keeps any stretch in `xf`: across the column it makes letters that lie on their
    /// side taller and characters that stand upright wider, so no one Horizontal Scale gives both.
    ///
    /// Type on a path bakes only the uniform part of the scale (the vertical one) and keeps any
    /// stretch in `xf`: its brackets and glyphs sit at fractions of the path's length, which a
    /// non-uniform scale of the path would move, and a uniform one keeps.
    /// Area type with an inset and type with inline graphics do too: an inset is one value for four
    /// sides, and an inline graphic keeps its own proportions.
    pub fn scale_text_attributes(&mut self) -> bool {
        matches!(self.try_scale_text_attributes(), Ok(true))
    }

    /// Bake the scale, reporting when a visible character contour cannot retain its appearance.
    /// An error leaves the object untouched.
    ///
    /// Under an uneven scale a gradient fitted to the type is placed where it is drawn when fitting
    /// it to the scaled type would reshape it. It is measured on [`Self::local_bounds`]. Type that
    /// draws nothing keeps its gradients fitted, so they fit the characters typed into it later.
    pub fn try_scale_text_attributes(&mut self) -> Result<bool, &'static str> {
        self.bake_scale(true, false)
    }

    /// [`Self::try_scale_text_attributes`] for type that is joined to other type: every fitted
    /// gradient stays fitted, so it fits the joined type.
    pub fn try_scale_text_attributes_to_join(&mut self) -> Result<bool, &'static str> {
        self.bake_scale(false, false)
    }

    /// Takes the even scale `k` out of `xf` and into the lengths of the type, which stays drawn as
    /// it is: the rest of `xf` stays, and so does what was measured of the type. The lengths are
    /// without the noise of the multiplication ([`round_drawn_length`]). `tabbed`: type goes to tab
    /// stops somewhere in the story ([`Self::uses_tab_stops`]), so the distance between the implicit
    /// ones takes the scale; without it, type on the standard grid of them stays on that grid.
    /// Whether it did: type that can't take the scale, or would then have values that a document
    /// doesn't keep ([`Self::keep_type_values_in_range`], [`CharStyle::keep_stroke_in_range`]), stays
    /// untouched.
    pub fn take_scale(&mut self, k: f64, tabbed: bool) -> bool {
        let mut grown = self.clone();
        grown.xf = Affine::scale(k);
        if !k.is_finite() || k <= 0.0 || !matches!(grown.bake_scale(true, true), Ok(true)) {
            return false;
        }
        let mut paragraphs = self.paragraph_styles();
        for para in &mut paragraphs {
            let standard = para.default_tab_interval.is_none();
            para.scale_lengths(k, k);
            if standard && !tabbed {
                para.default_tab_interval = None;
            }
        }
        grown.set_paragraph_styles(paragraphs);
        grown.area.scale_unused_gutters(k);
        // The hash that keeps the file's lines in use covers the paragraphs and the gutters.
        if self.source_lines_in_use().is_some() {
            grown.renew_source_lines();
        }
        let mut kept = grown.clone();
        kept.keep_type_values_in_range();
        kept.runs.iter_mut().for_each(|run| run.style.keep_stroke_in_range());
        if kept != grown {
            return false;
        }
        let [a, b, c, d, e, f] = self.xf.as_coeffs();
        grown.xf = Affine::new([a / k, b / k, c / k, d / k, e, f]);
        let larger = |r: Rect| Affine::scale(k).transform_rect_bbox(r);
        grown.cached_bounds = self.cached_bounds.map(larger);
        grown.cached_baselines = self.cached_baselines.iter().map(|(from, to)| (Affine::scale(k) * *from, Affine::scale(k) * *to)).collect();
        grown.cached_ink = self.cached_ink.map(|(bounds, ink)| (larger(bounds), ink.map(larger)));
        grown.cached_fit = self.cached_fit.map(|(bounds, fit)| (larger(bounds), fit));
        *self = grown;
        true
    }

    /// Whether some of the type goes to a tab stop: it has a tab, or a list, whose text starts at one.
    pub fn uses_tab_stops(&self) -> bool {
        self.runs.iter().any(|run| run.text.contains('\t')) || self.paragraph_styles().iter().any(|para| para.list.is_some())
    }

    /// Bakes the scale of `xf` into the attributes. `keep_fitted`: a fitted gradient that an uneven
    /// scale would reshape is placed where it is drawn. `tidy`: the characters' lengths are without
    /// the noise of the multiplication, as those of the paragraphs always are.
    fn bake_scale(&mut self, keep_fitted: bool, tidy: bool) -> Result<bool, &'static str> {
        let Some(mut scale) = self.style_scale() else { return Ok(false) };
        let [a, b, c, d, _, _] = self.xf.as_coeffs();
        let (mut sx, sy) = (a.hypot(b), c.hypot(d));
        // Characters a Horizontal Scale would draw another way keep a stretch on the object.
        if !self.proxy_styles().all(CharStyle::takes_stretch) {
            scale.horizontal = 1.0;
            sx = sy;
        }
        if sx <= 1e-12 || sy <= 1e-12 {
            return Ok(false);
        }
        if self.vertical || matches!(self.kind, TextKind::OnPath { .. }) {
            scale.horizontal = 1.0;
            sx = sy;
        }
        let inset = matches!(self.kind, TextKind::Area { .. }) && self.area.inset > 0.0;
        if inset || self.runs.iter().any(|run| run.inline.is_some()) {
            scale.horizontal = 1.0;
            sx = sy;
        }
        if (scale.points - 1.0).abs() <= 1e-12 && (scale.horizontal - 1.0).abs() <= 1e-12 {
            return Ok(false);
        }
        // Character paints and strokes, an area's frame and a path type's path are drawn through
        // `xf`: give them the scale `xf` loses, so they look the same, and the frame (and so the
        // line breaks) and the path stay where they were.
        let grow = Affine::scale_non_uniform(sx, sy);
        // One weight can't follow an uneven scale: it takes the mean, `Scaling::factor` of `grow`,
        // written so that an even scale stays exact and `sx * sy` can't overflow.
        let stroke_scale = sy * (sx / sy).sqrt();
        // Unplaced run gradients fit the layout bounds.
        let fitted_to = (keep_fitted && !crate::node::keeps_gradient_fit(grow) && self.draws_characters()).then(|| self.local_bounds());
        let mut baked = Vec::with_capacity(self.runs.len());
        for run in &self.runs {
            let Some(mut style) = Self::scaled_char_style(&run.style, scale) else { return Ok(false) };
            scale_contour(&mut style.fill, sx, sy)?;
            if style.has_stroke() {
                scale_contour(&mut style.stroke, sx, sy)?;
            }
            if let Some(bounds) = fitted_to {
                let scaled = grow.transform_rect_bbox(bounds);
                pin_fitted_gradient(&mut style.fill, bounds, scaled, grow);
                if style.has_stroke() {
                    let from = stroke_paint_bounds(bounds, style.stroke_width);
                    let to = stroke_paint_bounds(scaled, style.stroke_width * stroke_scale);
                    pin_fitted_gradient(&mut style.stroke, from, to, grow);
                }
            }
            style.transform_placed_paints(grow);
            style.stroke_width *= stroke_scale;
            if let Some(dash) = &mut style.stroke_dash {
                dash.scale(stroke_scale);
            }
            baked.push(if tidy { tidied(style) } else { style });
        }
        let breaks_as_in_file = self.source_lines_in_use().is_some();
        let spaced_as_in_file = self.source_spacing_in_use().is_some();
        for (run, style) in self.runs.iter_mut().zip(baked) {
            run.style = style;
            if let Some(inline) = &mut run.inline {
                inline.baseline_shift = round_drawn_length(inline.baseline_shift * scale.points);
            }
        }
        let across = scale.points * scale.horizontal;
        let (along, between) = if self.vertical { (scale.points, across) } else { (across, scale.points) };
        if let Some(width) = self.whole_widths().map(|unit| unit * along).filter(|w| *w > 0.0) {
            self.whole_width = width.min(crate::MAX_COORD);
        }
        // A paragraph that only implicit tab stops would change keeps the standard grid when no tab
        // goes to one, as new type of its size has it.
        let tabs = self.runs.iter().any(|run| run.text.contains('\t'));
        for para in self.para_styles_mut() {
            let before = para.clone();
            para.scale_lengths(along, between);
            if !tabs && para.list.is_none() && (ParaStyle { default_tab_interval: None, ..para.clone() }) == before {
                *para = before;
            }
            para.keep_spacing_in_range();
        }
        self.normalize_paras();
        match self.kind {
            TextKind::Area { .. } => self.area.scale_lengths(along, between),
            TextKind::OnPath { .. } => self.path_spacing = round_drawn_length(self.path_spacing * scale.points),
            TextKind::Point => {}
        }
        self.xf *= Affine::scale_non_uniform(1.0 / sx, 1.0 / sy);
        match &mut self.kind {
            TextKind::Area { frame } => frame.transform(grow),
            TextKind::OnPath { path, .. } => path.transform(grow),
            TextKind::Point => {}
        }
        // The type and its frame grew together: its lines are the same.
        if breaks_as_in_file {
            self.renew_source_lines();
        }
        if spaced_as_in_file {
            self.renew_source_spacing();
        }
        self.cached_bounds = None;
        self.cached_baselines.clear();
        self.cached_ink = None;
        self.cached_fit = None;
        Ok(true)
    }

    /// With System Layout on or Fractional Widths off, what each advance is a multiple of
    /// ([`Self::whole_width`]; a value that isn't a positive number counts as 1 pt). None: advances
    /// are fractions of a point.
    pub fn whole_widths(&self) -> Option<f64> {
        let unit = self.whole_width;
        (self.system_layout || !self.fractional_widths).then_some(if unit.is_finite() && unit > 0.0 { unit } else { 1.0 })
    }

    /// Turns System Layout and Fractional Widths on or off. Type that gets whole-point advances or
    /// no longer has them forgets [`Self::whole_width`]: they are whole points when it gets them.
    pub fn set_whole_widths(&mut self, system_layout: bool, fractional_widths: bool) {
        let had = self.whole_widths().is_some();
        (self.system_layout, self.fractional_widths) = (system_layout, fractional_widths);
        if !(had && self.whole_widths().is_some()) {
            self.whole_width = 1.0;
        }
    }

    pub fn point(origin: Point, text: &str, style: CharStyle) -> Self {
        Self {
            vertical: false,
            kind: TextKind::Point,
            xf: Affine::translate(origin.to_vec2()),
            runs: vec![TextRun::new(text, style)],
            ruby: Vec::new(),
            para: ParaStyle::default(),
            paras: Vec::new(),
            first_para_continues: false,
            first_para_lead: None,
            polytonic_ends: PolytonicEnds::default(),
            area: AreaOptions::default(),
            path_effect: PathEffect::default(),
            path_align: PathAlign::default(),
            path_spacing: 0.0,
            dynamic_text: false,
            wrap: Vec::new(),
            optical_margin: false,
            anti_alias: TypeAntiAlias::Sharp,
            system_layout: false,
            fractional_widths: true,
            whole_width: 1.0,
            list_count: 0,
            file_fonts: None,
            placed_composite_fonts: None,
            source_lines: None,
            cap_height_lines: false,
            source_spacing: None,
            list_level_counts: Vec::new(),
            type_path_paint: None,
            fitted: None,
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
            cached_fit: None,
        }
    }
    /// The list counts the story's earlier frames carry into this frame at each level
    /// ([`Self::list_count`] and [`Self::list_level_counts`]).
    pub fn list_counts(&self) -> ListCounts {
        ListCounts::from_parts(self.list_count, &self.list_level_counts)
    }
    /// Set the list counts the story's earlier frames carry into this frame ([`Self::list_counts`]).
    pub fn set_list_counts(&mut self, counts: ListCounts) {
        (self.list_count, self.list_level_counts) = counts.parts();
    }
    /// Set whether the first paragraph goes on from another frame ([`Self::first_para_continues`]). One
    /// that starts here has no [`Self::first_para_lead`].
    pub fn set_first_para_continues(&mut self, on: bool) {
        self.first_para_continues = on;
        if !on {
            self.first_para_lead = None;
        }
    }
    pub fn plain_text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
    /// The run that holds byte `at` of the text. None at or past its end.
    pub fn run_with(&self, at: usize) -> Option<&TextRun> {
        let mut end = 0;
        self.runs.iter().find(|r| {
            end += r.text.len();
            at < end
        })
    }
    /// The styles of runs that hold characters, in text order, or the first insertion style for empty text.
    pub fn proxy_styles(&self) -> impl Iterator<Item = &CharStyle> {
        let shows = self.proxy_run_filter();
        self.runs.iter().enumerate().filter(move |(i, run)| shows(*i, run)).map(|(_, run)| &run.style)
    }
    /// The runs whose existing paints the whole-text proxy represents.
    pub fn proxy_runs_mut(&mut self) -> impl Iterator<Item = &mut TextRun> {
        let shows = self.proxy_run_filter();
        self.runs.iter_mut().enumerate().filter(move |(i, run)| shows(*i, run)).map(|(_, run)| run)
    }
    fn proxy_run_filter(&self) -> impl Fn(usize, &TextRun) -> bool + use<> {
        let has_text = self.runs.iter().any(|run| !run.text.is_empty());
        move |i, run| if has_text { !run.text.is_empty() } else { i == 0 }
    }
    /// The first nonempty run's style, or the insertion style for empty text.
    pub(crate) fn proxy_style(&self) -> Option<&CharStyle> {
        self.proxy_styles().next()
    }
    /// The fonts the file this type came from carried ([`FileFonts`]) while its text is still the
    /// file's (at most [`MAX_FILE_FONTS`]); none once it was edited, and for other type.
    pub fn file_fonts_in_use(&self) -> &[FileFont] {
        match self.file_fonts.as_deref() {
            Some(f) if f.text == text_hash(self.runs.iter().map(|r| r.text.as_str())) => {
                f.fonts.get(..f.fonts.len().min(MAX_FILE_FONTS)).unwrap_or_default()
            }
            _ => &[],
        }
    }

    /// Does layout stack some of this type's characters as warichu ([`CharStyle::warichu`])? Not
    /// on a path, which sets them as they are. Exports that write live text write such type as
    /// outlines, as they do ruby: their text can't place the stacked lines.
    pub fn stacks_warichu(&self) -> bool {
        !matches!(self.kind, TextKind::OnPath { .. }) && self.runs.iter().any(|r| r.style.warichu && !r.text.is_empty())
    }
    /// Clamp the ruby spans to the plain text, drop empty/empty-reading ones and sort them.
    ///
    /// Called after loading and editing text: ranges from a file or an edit are untrusted, and a
    /// range past the text or an inverted one would lay out nothing (or panic in a silly place).
    pub fn normalize_ruby(&mut self) {
        let len: usize = self.runs.iter().map(|r| r.text.len()).sum();
        for r in &mut self.ruby {
            r.start = r.start.min(len);
            r.end = r.end.min(len);
            if r.start > r.end {
                std::mem::swap(&mut r.start, &mut r.end);
            }
            r.text = r.text.trim().to_string();
        }
        self.ruby.retain(|r| r.start < r.end && !r.text.is_empty());
        self.ruby.sort_by_key(|r| (r.start, r.end));
    }
    /// The ruby span covering byte `byte` of the plain text, if any.
    pub fn ruby_at(&self, byte: usize) -> Option<&RubySpan> {
        self.ruby.iter().find(|r| r.start <= byte && byte < r.end)
    }
    /// Ruby spans touching the plain-text byte range `start..end`, with their ranges ordered.
    pub fn ruby_in(&self, start: usize, end: usize) -> impl Iterator<Item = &RubySpan> {
        let (a, b) = (start.min(end), start.max(end));
        self.ruby.iter().filter(move |r| r.start < b && a < r.end)
    }
    /// Keep the ruby spans over the text after replacing plain-text bytes `start..end` with
    /// `inserted` bytes of text: spans after the edit move with the text, ones the edit runs into
    /// keep their start and end up where the replaced part ended. Call it after every edit of the
    /// runs (`vectorcraft_text::edit`), then [`Self::normalize_ruby`] has the last word.
    pub fn ruby_after_replace(&mut self, start: usize, end: usize, inserted: usize) {
        let (start, end) = (start.min(end), start.max(end));
        let delta = inserted as i64 - (end.saturating_sub(start)) as i64;
        let shift = |v: usize| -> usize { (v as i64 + delta).max(0) as usize };
        for r in &mut self.ruby {
            if r.end <= start {
                continue;
            }
            if r.start >= end {
                r.start = shift(r.start);
                r.end = shift(r.end);
            } else {
                r.start = r.start.min(start);
                r.end = shift(r.end).max(r.start);
            }
        }
        self.normalize_ruby();
    }
    /// Number of paragraphs (`\n`-separated; empty text has one).
    pub fn paragraph_count(&self) -> usize {
        1 + self.runs.iter().map(|r| r.text.bytes().filter(|&b| b == b'\n').count()).sum::<usize>()
    }
    /// Attributes of paragraph `i` (the last paragraph's past the end).
    pub fn para_at(&self, i: usize) -> &ParaStyle {
        self.paras.get(i).or(self.paras.last()).unwrap_or(&self.para)
    }
    /// The Justification… options the layout sets `para` with: its own, except that with Dynamic
    /// Text's Block on area type ([`Self::dynamic_text`]) the Desired word spacing is the word gap
    /// ([`AreaOptions::block_gaps`]), and Minimum and Maximum move out to it when it lies outside
    /// them. The paragraph keeps its own values, which apply again when Block is off.
    pub fn layout_justification(&self, para: &ParaStyle) -> JustificationOptions {
        let mut j = para.justification.clone();
        if self.dynamic_text && matches!(self.kind, TextKind::Area { .. }) {
            let gap = self.area.block_gaps().0;
            let [min, _, max] = j.word_spacing;
            j.word_spacing = [min.min(gap), gap, max.max(gap)];
        }
        j
    }
    /// Every paragraph's attributes, one per paragraph.
    pub fn paragraph_styles(&self) -> Vec<ParaStyle> {
        (0..self.paragraph_count()).map(|i| self.para_at(i).clone()).collect()
    }
    /// Set every paragraph's attributes from `styles` (one per paragraph; a short list repeats its
    /// last entry, a long one is cut).
    pub fn set_paragraph_styles(&mut self, styles: Vec<ParaStyle>) {
        if let Some(first) = styles.first() {
            self.para = first.clone();
        }
        self.paras = styles;
        self.normalize_paras();
    }
    /// The same attributes for every paragraph.
    pub fn set_all_paras(&mut self, style: ParaStyle) {
        self.para = style;
        self.paras.clear();
    }
    /// Re-establish the `paras` invariant: one entry per paragraph (cut, or extended with the
    /// last), `paras[0] == para`, and empty when every paragraph is alike.
    pub fn normalize_paras(&mut self) {
        if self.paras.is_empty() {
            return;
        }
        let n = self.paragraph_count();
        let last = self.paras.last().cloned().unwrap_or_default();
        self.paras.resize(n, last);
        if let Some(first) = self.paras.first_mut() {
            first.clone_from(&self.para);
        }
        if self.paras.iter().all(|p| *p == self.para) {
            self.paras.clear();
        }
    }
    /// Indices of the paragraphs that byte range `start..end` of the plain text touches (a caret
    /// touches its paragraph).
    pub fn paragraphs_in(&self, start: usize, end: usize) -> std::ops::Range<usize> {
        let text = self.plain_text();
        let (a, b) = (start.min(end).min(text.len()), start.max(end).min(text.len()));
        let index = |byte: usize| text.as_bytes().get(..byte).map_or(0, |s| s.iter().filter(|&&c| c == b'\n').count());
        index(a)..index(b) + 1
    }
    /// The list that the characters before byte `at` start ([`ParaList::typed`]) with the byte
    /// where their paragraph starts: when the plain text from the start of the paragraph up to
    /// `at` is a list's start followed by a space, and the paragraph is in no list. None otherwise,
    /// and for a first paragraph that continues from the frame before
    /// ([`TextObject::first_para_continues`]).
    pub fn typed_list_at(&self, at: usize) -> Option<(usize, ParaList)> {
        let text = self.plain_text();
        let before = text.get(..at)?;
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        let list = ParaList::typed(before[start..].strip_suffix(' ')?)?;
        let index = before.bytes().filter(|&b| b == b'\n').count();
        (!(index == 0 && self.first_para_continues) && self.para_at(index).list.is_none()).then_some((start, list))
    }
    /// Apply `f` to the attributes of paragraphs `range` (indices; None = every paragraph).
    pub fn edit_paras(&mut self, range: Option<std::ops::Range<usize>>, mut f: impl FnMut(&mut ParaStyle)) {
        match range {
            None => {
                f(&mut self.para);
                for p in &mut self.paras {
                    f(p);
                }
            }
            Some(r) => {
                let mut v = self.paragraph_styles();
                for p in v.iter_mut().take(r.end).skip(r.start) {
                    f(p);
                }
                self.set_paragraph_styles(v);
            }
        }
        self.normalize_paras();
    }
    /// Every stored paragraph style (`para` and the per-paragraph ones), for scans and renames.
    pub fn para_styles_mut(&mut self) -> impl Iterator<Item = &mut ParaStyle> {
        std::iter::once(&mut self.para).chain(self.paras.iter_mut())
    }
    /// Every stored paragraph style (`para` and the per-paragraph ones).
    pub fn para_styles(&self) -> impl Iterator<Item = &ParaStyle> {
        std::iter::once(&self.para).chain(self.paras.iter())
    }
    /// Update the paragraph styles for replacing bytes `start..end` of the current plain text by
    /// `insert` (call before changing the runs). The paragraph the range starts in keeps its
    /// style (merging paragraphs: the first one's wins); paragraphs the insertion starts take that
    /// style too (Return continues the paragraph it splits), without the number its list gives it
    /// ([`ParaList::start`]); later paragraphs keep theirs. When an insertion that starts new
    /// paragraphs is made at the start of a paragraph and some of that paragraph's text stays
    /// after it, that number moves with the text to the last paragraph the insertion starts.
    pub fn splice_paras(&mut self, start: usize, end: usize, insert: &str) {
        let added = insert.bytes().filter(|&b| b == b'\n').count();
        let numbered = |p: &ParaStyle| p.list.is_some_and(|l| l.start.is_some());
        // With one style for every paragraph, the new paragraphs take it as it is unless its list
        // gives the paragraph a number.
        if self.paras.is_empty() && (added == 0 || !numbered(&self.para)) {
            return;
        }
        let r = self.paragraphs_in(start, end);
        let v = self.paragraph_styles();
        let Some(mut keep) = v.get(r.start).cloned() else { return };
        let given = keep.list.and_then(|l| l.start);
        if let Some(l) = keep.list.as_mut() {
            l.start = None;
        }
        let mut out: Vec<ParaStyle> = v.iter().take(r.start + 1).cloned().collect();
        out.extend(std::iter::repeat_n(keep, added));
        let text = self.plain_text();
        let (at, to) = (start.min(end).min(text.len()), start.max(end).min(text.len()));
        let at_para_start = text.as_bytes().get(..at).is_some_and(|b| b.last().is_none_or(|&c| c == b'\n'));
        // The paragraph's text after the replaced bytes, which the last new paragraph then holds.
        let text_kept = r.len() == 1 && text.as_bytes().get(to).is_some_and(|&c| c != b'\n');
        if given.is_some() && added > 0 && at_para_start && text_kept {
            if let Some(l) = out.get_mut(r.start).and_then(|p| p.list.as_mut()) {
                l.start = None;
            }
            if let Some(l) = out.last_mut().and_then(|p| p.list.as_mut()) {
                l.start = given;
            }
        }
        out.extend(v.iter().skip(r.end).cloned());
        self.paras = out;
        if let Some(first) = self.paras.first() {
            self.para = first.clone();
        }
    }
    pub fn first_style(&self) -> CharStyle {
        self.runs.first().map(|r| r.style.clone()).unwrap_or_default()
    }
    /// Approximate bounds when no layout cache is available (0.55 em average advance).
    pub fn estimate_bounds(&self) -> Rect {
        let st = self.first_style();
        let text = self.plain_text();
        let lines: Vec<&str> = text.split('\n').collect();
        let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f64 * st.size * 0.55;
        let lead = st.effective_leading();
        Rect::new(0.0, -st.size * 0.8, w.max(1.0), -st.size * 0.8 + lead * lines.len().max(1) as f64)
    }
    /// The bounds in document space. Area type's frame and type on a path's path, when `xf` turns or
    /// slants them, are measured as the document has them; otherwise their box is carried by `xf`.
    pub fn bounds(&self) -> Option<Rect> {
        match &self.kind {
            TextKind::Area { frame: path } | TextKind::OnPath { path, .. } => {
                let [_, b, c, ..] = self.xf.as_coeffs();
                if b == 0.0 && c == 0.0 { path.bounds().map(|bounds| self.xf.transform_rect_bbox(bounds)) } else { transformed_bounds(path, self.xf) }
            }
            TextKind::Point => Some(self.xf.transform_rect_bbox(self.cached_bounds.unwrap_or_else(|| self.estimate_bounds()))),
        }
    }
    /// The cached ink of the glyphs in text space ([`Self::cached_ink`]): `Some(None)` when nothing
    /// draws, and `None` when it was not measured with the current `cached_bounds`.
    pub fn ink(&self) -> Option<Option<Rect>> {
        let (bounds, ink) = self.cached_ink?;
        (self.cached_bounds == Some(bounds)).then_some(ink)
    }
    /// Keeps `fit`, the factor the layout that gave the current `cached_bounds` scaled the
    /// characters' sizes by ([`Self::cached_fit`]).
    pub fn cache_fit(&mut self, fit: f64) {
        self.cached_fit = self.cached_bounds.filter(|_| fit != 1.0).map(|bounds| (bounds, fit));
    }
    /// The factor the layout draws the characters' stored sizes at ([`Self::cached_fit`]): 1 for type
    /// no setting fits, and for type whose fit was not kept with the current `cached_bounds`.
    pub fn fit_scale(&self) -> f64 {
        self.cached_fit.filter(|(bounds, _)| self.cached_bounds == Some(*bounds)).map_or(1.0, |(_, fit)| fit)
    }
    /// The box in text space of the letters of area type or type on a path, which can stand out of
    /// the frame or away from the path that [`Self::bounds`] measures: their ink ([`Self::ink`]),
    /// or the laid-out lines ([`Self::cached_bounds`]) when the ink was not measured with them.
    /// `None` for point type, whose bounds hold its letters, for type not laid out yet, and when
    /// nothing draws.
    pub fn letters_box(&self) -> Option<Rect> {
        if matches!(self.kind, TextKind::Point) {
            return None;
        }
        self.ink().unwrap_or(self.cached_bounds).filter(|b| b.width() > 0.0 || b.height() > 0.0)
    }
    /// How far, in document space, the letters of area type or type on a path can stand from the
    /// box of the frame or path ([`Self::letters_box`], [`Self::bounds`]), in any direction, with all
    /// that their strokes and fills can paint ([`Self::char_paint_reach`]). 0 when they stay in it.
    pub fn letters_past_bounds(&self) -> f64 {
        let (Some(letters), Some(b)) = (self.letters_box(), self.bounds()) else { return 0.0 };
        let o = self.char_paint_reach();
        let l = self.xf.transform_rect_bbox(letters).inflate(o, o);
        Vec2::new((b.x0 - l.x0).max(l.x1 - b.x1).max(0.0), (b.y0 - l.y0).max(l.y1 - b.y1).max(0.0)).hypot()
    }
    /// How far, in document space, the letters of type on a path that is not laid out yet can stand from
    /// the path: twice the largest character size with its baseline shift, and all that their strokes
    /// and fills can paint ([`Self::char_paint_reach`]). An inline graphic adds half its height, its width and
    /// its own shift to that of its run; one without [`crate::InlineArt::bounds`] counts as a square. 0 for
    /// other type, for type that [`Self::letters_box`] measures, and without letters.
    pub(crate) fn unmeasured_letters_reach(&self) -> f64 {
        let waits = matches!(self.kind, TextKind::OnPath { .. }) && self.cached_bounds.is_none();
        if !waits || self.runs.iter().all(|r| r.text.is_empty()) {
            return 0.0;
        }
        let graphic = |r: &TextRun| {
            r.inline.as_ref().map_or(0.0, |art| {
                let height = art.safe_scale() * r.style.size.abs();
                let sized = art.bounds.filter(|b| b.height() > 1e-9 && b.width().is_finite() && b.height().is_finite());
                let width = sized.map_or(height, |b| b.width() * (height / b.height()));
                // Stair Step puts the left edge on the path, and the other effects put the middle there.
                height / 2.0 + width + art.safe_shift().abs()
            })
        };
        let letters = |r: &TextRun| 2.0 * r.style.size.abs() * (r.style.h_scale.max(r.style.v_scale) / 100.0).max(1.0) + r.style.baseline_shift.abs();
        let scaled = |r: &TextRun| letters(r) + graphic(r);
        let local = self.runs.iter().map(scaled).filter(|reach| reach.is_finite()).fold(0.0, f64::max);
        local * crate::image_quad::max_stretch(self.xf) + self.char_paint_reach()
    }
    /// Can letters of area type paint outside its frame ([`Self::letters_box`], with
    /// [`Self::char_paint_reach_local`])? Taken to be so in a frame that is not an upright rectangle in
    /// text space, whose edges the letters can cross inside its box, and for type on a path with
    /// letters, which stand beside the path. `false` for point type. Unlike
    /// [`Self::letters_past_bounds`], the answer is the same however the type is turned.
    pub(crate) fn letters_leave_frame(&self) -> bool {
        use craft_geom::Shape;
        let Some(letters) = self.letters_box() else { return false };
        match &self.kind {
            TextKind::Point => false,
            TextKind::OnPath { .. } => true,
            TextKind::Area { frame } => {
                let o = self.char_paint_reach_local();
                frame.bounds().is_none_or(|b| {
                    // A rectangle is as large as its box.
                    let upright = frame.subpaths.len() == 1 && (frame.to_bezpath().area().abs() - b.area()).abs() <= b.area() * 1e-6;
                    !upright || b.union(letters.inflate(o, o)) != b
                })
            }
        }
    }
    /// Does it hold text that draws, as far as its ink was measured ([`Self::ink`])? Not empty type,
    /// type of blanks alone, or type none of whose lines fit its frame.
    fn draws_characters(&self) -> bool {
        self.runs.iter().any(|run| !run.text.is_empty()) && self.ink() != Some(None)
    }
    /// How far the characters' strokes paint past their glyphs, in document space: they stretch
    /// with the type, so this is the larger of their horizontal and vertical reaches.
    pub fn char_stroke_outset(&self) -> f64 {
        self.char_stroke_outset_at(self.axis_stretch())
    }
    /// [`Self::char_stroke_outset`] of type that the art around it can turn or bend: the strokes reach
    /// as far as the transform stretches them in any direction, not only along the axes.
    fn char_stroke_outset_turned(&self) -> f64 {
        let along = self.axis_stretch();
        // An even transform stretches every direction alike.
        let stretch = if is_similarity(self.xf) { along } else { crate::image_quad::max_stretch(self.xf).max(along) };
        self.char_stroke_outset_at(stretch)
    }
    /// The reach of the characters' strokes with their weights scaled by `stretch`.
    fn char_stroke_outset_at(&self, stretch: f64) -> f64 {
        self.runs
            .iter()
            .filter(|r| r.style.has_stroke())
            .map(|r| r.style.stroke_weight_outset() * stretch + self.transformed_outset(r.style.stroke.contour_outset()))
            .fold(0.0, f64::max)
    }
    /// The most that the transform stretches a circle in text space along the document's axes.
    fn axis_stretch(&self) -> f64 {
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        a.hypot(c).max(b.hypot(d))
    }
    /// How far the characters' strokes paint past their glyphs in text space.
    pub fn char_stroke_outset_local(&self) -> f64 {
        self.runs.iter().map(|r| r.style.stroke_outset()).fold(0.0, f64::max)
    }
    /// How far the characters' strokes ([`Self::char_stroke_outset_local`]) and outward contour fills
    /// paint past their glyphs in text space.
    pub(crate) fn char_paint_outset_local(&self) -> f64 {
        self.char_stroke_outset_local().max(self.char_fill_outset())
    }
    /// How much farther than their outsets ([`crate::CharStyle::stroke_outset`]) the characters'
    /// strokes can paint, in text space: their miter spikes and the corners of square caps
    /// ([`StrokeLayer::reach`]). 0 without a stroke.
    pub(crate) fn char_stroke_spike_local(&self) -> f64 {
        let strokes = self.runs.iter().map(|r| &r.style).filter(|s| s.has_stroke());
        strokes.map(|s| s.stroke_layer().reach() - s.stroke_outset()).fold(0.0, f64::max)
    }
    /// The horizontal and vertical visual margins of the character strokes. The transform maps
    /// a circular outset in text space to an ellipse, whose extrema follow its two rows.
    pub fn char_stroke_outsets(&self) -> Vec2 {
        self.char_stroke_outsets_in(Affine::IDENTITY)
    }
    /// [`Self::char_stroke_outsets`] along the axes of the frame that `frame` maps document
    /// coordinates to.
    pub fn char_stroke_outsets_in(&self, frame: Affine) -> Vec2 {
        let margin = self.char_stroke_outset_local();
        let [a, b, c, d, ..] = (frame * self.xf).as_coeffs();
        Vec2::new(a.hypot(c) * margin, b.hypot(d) * margin)
    }
    /// How far outward contour gradients on the character fills grow the visual bounds, in
    /// document space.
    pub fn char_fill_paint_outset(&self) -> f64 {
        self.transformed_outset(self.char_fill_outset())
    }
    /// Returns the margin for outlined character strokes: the weights stretch with the type, and
    /// the contour distances stay in document units.
    fn outlined_char_stroke_outset(&self) -> f64 {
        let stretch = self.axis_stretch();
        self.runs
            .iter()
            .filter(|r| r.style.has_stroke())
            .map(|r| r.style.stroke_weight_outset() * stretch + r.style.stroke.contour_outset())
            .fold(0.0, f64::max)
    }
    /// Returns the horizontal and vertical margins of the character strokes of type drawn through
    /// `h`, around the box it is drawn in there. Under a transform that is not a similarity,
    /// the canvas outlines the strokes in flat space and projects them with the glyphs, so a
    /// projection that enlarges them widens the margins past [`Self::outlined_char_stroke_outset`].
    /// Under a similarity, the margins are that outset. Contour distances stay in document units.
    pub(crate) fn projected_char_stroke_outsets(&self, h: &craft_geom::Homography) -> Vec2 {
        let margin = self.outlined_char_stroke_outset();
        let start = Vec2::new(margin, margin);
        if is_similarity(self.xf) {
            return start;
        }
        // Measuring the corners walks the whole frame or path, so every run takes the same ones.
        let Some(corners) = self.flat_corners() else { return start };
        let Some(drawn) = box_through(corners, h, Vec2::ZERO) else { return start };
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        let (sx, sy) = (a.hypot(c), b.hypot(d));
        self.runs.iter().filter(|r| r.style.has_stroke()).fold(start, |acc, r| {
            let w = r.style.stroke_weight_outset();
            let Some(reach) = box_through(corners, h, Vec2::new(w * sx, w * sy)) else { return acc };
            let contour = r.style.stroke.contour_outset();
            Vec2::new(
                acc.x.max((drawn.x0 - reach.x0).max(reach.x1 - drawn.x1) + contour),
                acc.y.max((drawn.y0 - reach.y0).max(reach.y1 - drawn.y1) + contour),
            )
        })
    }
    /// Returns the larger of the outlined stroke margin and the unscaled fill contour margin.
    pub fn outlined_char_paint_outset(&self) -> f64 {
        self.outlined_char_stroke_outset().max(self.char_fill_outset())
    }
    /// How far character paint grows the visual bounds, in document space.
    pub fn char_paint_outset(&self) -> f64 {
        self.char_stroke_outset().max(self.char_fill_paint_outset())
    }
    /// [`Self::char_paint_outset`] of type that the art around it can turn or bend.
    pub(crate) fn char_paint_outset_turned(&self) -> f64 {
        self.char_stroke_outset_turned().max(self.char_fill_paint_outset())
    }
    /// The radius, in document space, of a circle around each point of the glyphs that holds the
    /// margins the visual bounds take for the character paint, drawn through `h` for type in
    /// perspective. Placing the type by a further transform grows those margins at most by this
    /// radius times the transform's largest stretch ([`crate::image_quad::max_stretch`]).
    pub(crate) fn char_paint_radius(&self, h: Option<&craft_geom::Homography>) -> f64 {
        use std::f64::consts::SQRT_2;
        // Contour fill margins are measured for a square rather than a circle.
        let fill = self.char_fill_outset() * SQRT_2;
        let stretch = crate::image_quad::max_stretch(self.xf);
        match h {
            Some(h) => self.projected_char_stroke_outsets(h).hypot().max(fill * stretch.max(1.0)),
            None => self.runs.iter().map(|r| r.style.stroke_outset()).fold(fill, f64::max) * stretch,
        }
    }
    /// Character stroke caps, joins and outward gradient fills in the text's local space.
    pub fn char_paint_reach_local(&self) -> f64 {
        self.char_stroke_reach_local().max(self.char_fill_outset())
    }
    /// Conservative reach of character paint when the text is transformed.
    pub fn char_paint_reach(&self) -> f64 {
        self.char_stroke_reach().max(self.transformed_outset(self.char_fill_outset()))
    }
    /// [`Self::char_paint_reach`] of the character fills and strokes whose paint and opacity `shows` picks.
    pub fn char_paint_reach_of(&self, shows: impl Fn(&Paint, f32) -> bool) -> f64 {
        let fill = |r: &TextRun| if shows(&r.style.fill, r.style.fill_opacity) { r.style.fill.contour_outset() } else { 0.0 };
        let stroke = |r: &TextRun| {
            let stroke = r.style.has_stroke().then(|| r.style.stroke_layer());
            stroke.filter(|st| shows(&st.paint, st.opacity)).map_or(0.0, |st| st.reach())
        };
        self.transformed_outset(self.runs.iter().map(|r| fill(r).max(stroke(r))).fold(0.0, f64::max))
    }
    /// How far the characters' strokes can paint past their glyphs, their miter spikes and square
    /// caps included ([`StrokeLayer::reach`]), in document space: what a change of the type must
    /// redraw. They stretch with the type, so this is as far as its transform takes them on either
    /// axis. The visual bounds take [`Self::char_stroke_outsets`].
    pub fn char_stroke_reach(&self) -> f64 {
        self.transformed_outset(self.char_stroke_reach_local())
    }
    fn char_fill_outset(&self) -> f64 {
        self.runs.iter().map(|r| r.style.fill.contour_outset()).fold(0.0, f64::max)
    }
    fn char_stroke_reach_local(&self) -> f64 {
        self.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.style.stroke_layer().reach()).fold(0.0, f64::max)
    }
    fn transformed_outset(&self, reach: f64) -> f64 {
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        reach * (a.abs() + c.abs()).max(b.abs() + d.abs())
    }
    /// Text that follows a path ([`Self::fitted`]) keeps its distance from it at the transform's
    /// average scale (the square root of its area scale).
    pub fn transform(&mut self, a: Affine) {
        self.xf = a * self.xf;
        let scale = a.determinant().abs().sqrt();
        if let Some(fitted) = &mut self.fitted
            && scale.is_finite()
            && scale > 0.0
        {
            fitted.distance *= scale;
        }
    }
    /// Type on a path's path in document space; None for other type.
    pub fn type_path(&self) -> Option<PathData> {
        match &self.kind {
            TextKind::OnPath { path, .. } => Some(path.transformed(self.xf)),
            _ => None,
        }
    }
    /// Flip type on a path to the other side of its path (Type on a Path Options › Flip, or its
    /// centre bracket dragged across the path): the path runs the other way and the brackets swap
    /// ends, so the type keeps its stretch of the path. Type that starts before an open path's start
    /// ([`TextKind::path_text_start`]) starts at its start bracket after the flip: the part of its
    /// span before the path's start would come after the path's end. False, changing nothing, for
    /// other type.
    pub fn flip_on_path(&mut self) -> bool {
        let Some((s, e)) = self.kind.path_span() else { return false };
        let TextKind::OnPath { path, start, end } = &mut self.kind else { return false };
        reverse_from_end(path);
        if path.is_closed() {
            *start = (1.0 - e).rem_euclid(1.0);
            *end = (e - s < 1.0 - 1e-9).then(|| (1.0 - s).rem_euclid(1.0));
        } else {
            *start = 1.0 - e;
            *end = (s > 1e-9).then_some(1.0 - s);
        }
        // The type path stays where it is, now on the other side of the letters.
        if let Some(fitted) = &mut self.fitted {
            fitted.reversed = !fitted.reversed;
            fitted.distance = -fitted.distance;
        }
        true
    }
    /// Make this area type in the new frame `frame` (in text space), whose lines are measured as those
    /// of new type are ([`Self::cap_height_lines`]). [`Self::reframe`] changes the frame of area type.
    pub fn set_new_frame(&mut self, frame: PathData) {
        self.kind = TextKind::Area { frame };
        self.cap_height_lines = true;
    }
    /// Area type's frame (the type area) in document space; None for other type.
    pub fn area_frame(&self) -> Option<PathData> {
        match &self.kind {
            TextKind::Area { frame } => Some(frame.transformed(self.xf)),
            _ => None,
        }
    }
    /// The type path in document space: area type's frame or type on a path's path; None for
    /// point type, which has none.
    pub fn type_path_outline(&self) -> Option<PathData> {
        self.area_frame().or_else(|| self.type_path())
    }
    /// The type path's stored appearance ([`Self::type_path_paint`]) when one of its fills and strokes
    /// has paint or the path has a visible object effect that draws without paint: Crop Marks, one that
    /// makes pixels ([`crate::Effect::paints_without_input`]) or a plug-in, which can paint its own art.
    /// None for point type, and for any other type path. Under a
    /// [`MarkedFramesLeftOut`](crate::marks::MarkedFramesLeftOut), a path with visible Crop Marks counts
    /// only when a fill, a stroke or another effect of it draws.
    pub fn type_path_appearance(&self) -> Option<&crate::Appearance> {
        if matches!(self.kind, TextKind::Point) {
            return None;
        }
        self.type_path_paint.as_deref().filter(|a| {
            if a.effects.iter().any(|e| e.paints_without_input() || (e.visible && e.id.starts_with("plugin."))) {
                true
            } else if a.has_crop_marks() {
                !crate::marks::MarkedFramesLeftOut::on() || a.has_visible_fill() || a.painted_strokes().any(|s| s.width > 0.0)
            } else {
                a.items.iter().any(|i| !i.paint().is_none())
            }
        })
    }
    /// Does this have a type path with visible Crop Marks, whatever
    /// [`MarkedFramesLeftOut`](crate::marks::MarkedFramesLeftOut) leaves out?
    pub(crate) fn has_marked_type_path(&self) -> bool {
        !matches!(self.kind, TextKind::Point) && self.type_path_paint.as_deref().is_some_and(crate::Appearance::has_crop_marks)
    }
    /// How far the type path's strokes paint past it, in document space (0 without any).
    pub fn type_path_outset(&self) -> f64 {
        self.type_path_appearance().map_or(0.0, crate::Appearance::outset)
    }
    /// Reshape area type's frame by `a`, a document-space transform, keeping the type at its size
    /// (a bounding-box resize: the text reflows, it isn't scaled). False, changing nothing, for
    /// other type, a degenerate `xf` or a frame that would not be finite.
    pub fn transform_area(&mut self, a: Affine) -> bool {
        let xf = self.xf;
        self.reshape_area(|frame, to_text| {
            frame.transform(to_text * a * xf);
            true
        })
    }
    /// Move anchors `refs` (subpath, anchor) of area type's frame by `d` in document space, with
    /// their handles (a Direct Selection drag of a frame corner or edge). False, changing
    /// nothing, when an anchor doesn't exist, or as [`Self::transform_area`].
    pub fn move_area_anchors(&mut self, refs: &[(usize, usize)], d: Vec2) -> bool {
        self.reshape_area(|frame, to_text| move_anchors(frame, to_text, refs, d))
    }
    /// Move anchors `refs` (subpath, anchor) of type on a path's path by `d` in document space,
    /// with their handles (a Direct Selection drag of an anchor); the brackets keep their
    /// fractions of the path. False, changing nothing, for other type, when an anchor doesn't
    /// exist, a degenerate `xf` or a path that would not be finite.
    pub fn move_path_anchors(&mut self, refs: &[(usize, usize)], d: Vec2) -> bool {
        matches!(self.kind, TextKind::OnPath { .. }) && self.reshape_local(|path, to_text| move_anchors(path, to_text, refs, d))
    }
    /// Move the out (`out`) or in direction handle of anchor `ai` of subpath `si` of type on a
    /// path's path to `pos` in document space, as a path's anchor takes it
    /// ([`craft_geom::Anchor::set_handle`]; `independent`: that side only, the anchor a
    /// corner): a Direct Selection drag of a handle (#3565). The handle is set in document space,
    /// so a smooth anchor keeps its other handle's length as drawn; the brackets keep their
    /// fractions of the path. False, changing nothing, for other type, when the anchor doesn't
    /// exist, a degenerate `xf` or a path that would not be finite.
    pub fn set_path_handle(&mut self, (si, ai): (usize, usize), out: bool, pos: Point, independent: bool) -> bool {
        self.set_path_handle_with_symmetry((si, ai), out, pos, independent, false)
    }
    /// [`Self::set_path_handle`] with an optional mirror of the opposite handle about the anchor
    /// in document space, preserving the anchor kind. `independent` takes precedence, and at an
    /// open end of the path, where no segment leaves the anchor on that side, the handle moves as
    /// it would without `symmetric`. Both handles are edited in one reshape, using the same validated
    /// document-to-text map.
    pub fn set_path_handle_with_symmetry(&mut self, (si, ai): (usize, usize), out: bool, pos: Point, independent: bool, symmetric: bool) -> bool {
        let xf = self.xf;
        matches!(self.kind, TextKind::OnPath { .. })
            && self.reshape_local(|path, to_text| {
                let mirror = symmetric && !independent && path.subpaths.get(si).is_some_and(|sp| sp.has_segment(ai, !out));
                let Some(a) = path.anchor_mut(si, ai) else { return false };
                let mut drawn = a.transform(xf);
                drawn.set_handle(out, pos, independent);
                if mirror {
                    let opposite = drawn.p - (pos - drawn.p);
                    if out { drawn.h_in = opposite } else { drawn.h_out = opposite }
                }
                *a = drawn.transform(to_text);
                true
            })
    }
    /// Scale both direction handles of anchor `ai` of subpath `si` of type on a path's path by one
    /// factor, the one that takes the out (`out`) or in handle to the point of its line nearest
    /// `pos` in document space ([`crate::handles::handle_factor`]). False, changing nothing, as
    /// [`Self::set_path_handle`], and for a handle with no length.
    pub fn scale_path_handles(&mut self, (si, ai): (usize, usize), out: bool, pos: Point) -> bool {
        let xf = self.xf;
        matches!(self.kind, TextKind::OnPath { .. })
            && self.reshape_local(|path, _| {
                let Some(a) = path.anchor_mut(si, ai) else { return false };
                // The factor is the page's. Scaling along a line is the same in text space, so the
                // stored handles take it as they are and the stored anchor keeps its exact place.
                let factor = crate::handles::handle_factor(a.transform(xf), out, pos);
                let Some(scaled) = factor.and_then(|f| crate::handles::scaled_by(*a, f)) else { return false };
                *a = scaled;
                true
            })
    }
    /// Replace type on a path's path with `path`, given in document space; the brackets keep their
    /// fractions of the path. False, changing nothing, for other type, a degenerate `xf` or a path
    /// that would not be finite.
    pub fn set_type_path(&mut self, path: &PathData) -> bool {
        matches!(self.kind, TextKind::OnPath { .. }) && self.set_type_path_outline(path)
    }
    /// Replace the type path ([`Self::type_path_outline`]) of area type or type on a path with
    /// `path`, given in document space. False, changing nothing, for point type, a degenerate `xf`
    /// or a path that would not be finite.
    pub fn set_type_path_outline(&mut self, path: &PathData) -> bool {
        self.reshape_local(|frame, to_text| {
            *frame = path.transformed(to_text);
            true
        })
    }
    /// Edit a copy of the area frame with `f` (given the document → text space map) and keep it
    /// when `f` succeeds and the result is finite.
    fn reshape_area(&mut self, f: impl FnOnce(&mut PathData, Affine) -> bool) -> bool {
        matches!(self.kind, TextKind::Area { .. }) && self.reshape_local(f)
    }
    /// Whether the object's transform can map an edit to its frame or type path.
    pub fn can_reshape_path(&self) -> bool {
        let det = self.xf.determinant();
        det.is_finite() && det.abs() >= 1e-12 && matches!(self.kind, TextKind::Area { .. } | TextKind::OnPath { .. })
    }

    /// [`Self::reshape_area`] for the area frame or type on a path's path.
    fn reshape_local(&mut self, f: impl FnOnce(&mut PathData, Affine) -> bool) -> bool {
        if !self.can_reshape_path() {
            return false;
        }
        let to_text = self.xf.inverse();
        let (TextKind::Area { frame } | TextKind::OnPath { path: frame, .. }) = &mut self.kind else { return false };
        let mut next = frame.clone();
        if !f(&mut next, to_text) || !next.anchors().all(|(_, _, a)| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
            return false;
        }
        *frame = next;
        true
    }
    /// Scale the character strokes' weights and dashes by `s` (they are drawn in text space, so
    /// `1 / scale` keeps their weight through a transform that scales the type).
    pub fn scale_char_strokes(&mut self, s: f64) {
        for r in &mut self.runs {
            r.style.stroke_width *= s;
            if let Some(d) = &mut r.style.stroke_dash {
                d.scale(s);
            }
        }
    }
    /// Layout bounds in text space (the layout cache, else the estimate): the box an unplaced run
    /// gradient fits, as the renderers lay it out.
    pub fn local_bounds(&self) -> Rect {
        self.cached_bounds.unwrap_or_else(|| self.estimate_bounds())
    }
    /// The corners in document space of the type's own box, turned, slanted or mirrored with it: the
    /// layout of point type ([`Self::local_bounds`]), or the box in text space of area type's frame or
    /// of the path of type on a path. They are the box's top left, top right, bottom right and bottom
    /// left in text space, in that order. `None` when the frame or path has no points.
    pub fn placed_corners(&self) -> Option<[Point; 4]> {
        let b = match &self.kind {
            TextKind::Point => self.local_bounds(),
            TextKind::Area { frame: path } | TextKind::OnPath { path, .. } => path.bounds()?,
        };
        Some([(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| self.xf * Point::new(x, y)))
    }
    /// The corners on the flat page of the box that type in perspective is measured by: its own box
    /// ([`Self::placed_corners`]), or its upright bounds ([`Self::bounds`]) when the empty corners of a
    /// turned round frame's or curved path's own box stand out of them, and when that of a straight path
    /// is a line. `None` for type without bounds.
    pub fn flat_corners(&self) -> Option<[Point; 4]> {
        let (b, own) = (self.bounds()?, self.placed_corners()?);
        // The bounds and the corners of one box differ by the rounding of their coordinates.
        let far = [b.x0, b.y0, b.x1, b.y1].into_iter().fold(1.0_f64, |far, v| far.max(v.abs()));
        let held = b.inflate(1e-9 * far, 1e-9 * far);
        let upright = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from);
        let line = (own[1] - own[0]).cross(own[3] - own[0]) == 0.0;
        Some(if !line && own.iter().all(|p| held.contains(*p)) { own } else { upright })
    }
    /// The box on the page of the type drawn through `h`: around the projection of its
    /// [`Self::flat_corners`]. `None` when one does not project in front of the viewer, and for type
    /// without bounds.
    pub fn projected_box(&self, h: &craft_geom::Homography) -> Option<Rect> {
        box_through(self.flat_corners()?, h, Vec2::ZERO)
    }
    /// The baselines in text space (the layout cache): for point type with none cached, the first
    /// one across [`Self::local_bounds`] (down the first column's centre line for vertical type).
    pub fn baselines(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        let first = (self.cached_baselines.is_empty() && matches!(self.kind, TextKind::Point)).then(|| {
            let b = self.local_bounds();
            if self.vertical { (Point::new(0.0, b.y0), Point::new(0.0, b.y1)) } else { (Point::new(b.x0, 0.0), Point::new(b.x1, 0.0)) }
        });
        self.cached_baselines.iter().copied().chain(first)
    }
    /// Keeps every run's size, leading, baseline shift and scales in range
    /// ([`CharStyle::keep_dimensions_in_range`]) and every paragraph's indents, spacing and tab
    /// stops ([`ParaStyle::keep_spacing_in_range`]). The width of whole-point advances
    /// ([`Self::whole_width`]) is kept to [`crate::MAX_COORD`], and one that isn't positive becomes 1.
    pub fn keep_type_values_in_range(&mut self) {
        for r in &mut self.runs {
            r.style.keep_dimensions_in_range();
        }
        for p in self.para_styles_mut() {
            p.keep_spacing_in_range();
        }
        self.whole_width = if self.whole_width > 0.0 { self.whole_width.min(crate::MAX_COORD) } else { 1.0 };
    }
}

impl crate::Node {
    /// Keeps the values a file or a client sets in this object and all it holds (opacity-mask art
    /// included) within their ranges: the type's character dimensions, indents, paragraph spacing
    /// and tab stops ([`TextObject::keep_type_values_in_range`]), its ruby spans
    /// ([`TextObject::normalize_ruby`]: a range past the text, an inverted one or an empty reading
    /// would lay out nothing), and the superscript, subscript and small caps proportions of the
    /// type ([`CharStyle::keep_scripts_in_range`]). Graph label styles keep their dimensions and
    /// proportions in range too. It recurses through
    /// the art: call it on art no deeper than [`crate::depth::MAX_DEPTH`].
    pub fn keep_values_in_range(&mut self) {
        crate::placed_document::each_mut(self, &mut |n| {
            if let crate::NodeKind::Text(t) = &mut n.kind {
                t.keep_type_values_in_range();
                t.normalize_ruby();
                for r in &mut t.runs {
                    r.style.keep_scripts_in_range();
                }
            }
            if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
                let l = &mut g.label_styles;
                for st in [&mut l.values, &mut l.categories, &mut l.legend].into_iter().flatten() {
                    st.keep_dimensions_in_range();
                    st.keep_scripts_in_range();
                }
            }
        });
    }

    /// Keeps the strokes [`Self::transform`] scales in this object and all it holds (opacity-mask
    /// art included) within the ranges a document takes
    /// ([`crate::Appearance::keep_strokes_in_range`]): the objects' own and those of type paths. An
    /// importer calls it after it scales the art. A character's stroke is at the size of its type,
    /// whose transform scales it. It recurses through the art, as [`Self::keep_values_in_range`]
    /// does.
    pub fn keep_strokes_in_range(&mut self) {
        crate::placed_document::each_mut(self, &mut |n| {
            n.appearance.keep_strokes_in_range();
            if let crate::NodeKind::Text(t) = &mut n.kind
                && let Some(paint) = t.type_path_paint.as_deref_mut()
            {
                paint.keep_strokes_in_range();
            }
        });
    }
}

impl crate::Document {
    /// Keeps the values of the art of the layers, symbols, graph designs, pattern swatches and the
    /// pattern definition that pattern editing's Cancel puts back within their ranges
    /// ([`crate::Node::keep_values_in_range`]), and the same attributes of the character and
    /// paragraph styles. It recurses through the art: call it on a document no deeper than
    /// [`crate::depth::MAX_DEPTH`].
    pub fn keep_values_in_range(&mut self) {
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()));
        for root in roots {
            std::sync::Arc::make_mut(root).keep_values_in_range();
        }
        self.keep_style_dimensions_in_range();
        self.keep_style_scripts_in_range();
    }

    /// The character dimensions and paint opacities, indents, paragraph spacing and tab stops of the
    /// character and paragraph styles, kept as [`TextObject::keep_type_values_in_range`] keeps the
    /// type's, and a null miter limit of a style as the number type reads it as.
    fn keep_style_dimensions_in_range(&mut self) {
        // Styles store the attributes they set by their serialized names (a number, or null for
        // Auto leading); a number is rewritten only when it changes.
        for attrs in self.char_styles.iter_mut().map(|s| &mut s.attrs).chain(self.para_styles.iter_mut().map(|s| &mut s.char_attrs)) {
            let num = |k: &str| attrs.get(k).and_then(serde_json::Value::as_f64);
            let mut st = CharStyle { leading: num("leading"), ..CharStyle::default() };
            st.size = num("size").unwrap_or(st.size);
            st.h_scale = num("h_scale").unwrap_or(st.h_scale);
            st.v_scale = num("v_scale").unwrap_or(st.v_scale);
            st.baseline_shift = num("baseline_shift").unwrap_or(st.baseline_shift);
            st.tcy_up_down = num("tcyUpDown").unwrap_or(st.tcy_up_down);
            st.tcy_left_right = num("tcyLeftRight").unwrap_or(st.tcy_left_right);
            st.aki_left = num("akiLeft").unwrap_or(st.aki_left);
            st.aki_right = num("akiRight").unwrap_or(st.aki_right);
            st.tsume = num("tsume").unwrap_or(st.tsume);
            st.diacritic_horizontal = num("diacriticHorizontal").unwrap_or(st.diacritic_horizontal);
            st.diacritic_vertical = num("diacriticVertical").unwrap_or(st.diacritic_vertical);
            st.warichu_gap = num("warichuGap").unwrap_or(st.warichu_gap);
            st.warichu_scale = num("warichuScale").unwrap_or(st.warichu_scale);
            let opacities = ["fill_opacity", "stroke_opacity"].map(|k| {
                let fixed = num(k).filter(|v| !(0.0..=1.0).contains(v)).map(|v| v.clamp(0.0, 1.0));
                (k, fixed)
            });
            st.keep_dimensions_in_range();
            // Lines and the Line Breaking Options are whole numbers: a stored number outside the
            // range, or with a fraction, becomes the nearest whole number within it.
            let whole = [
                ("warichuLines", super::WARICHU_LINES, 2.0),
                ("warichuCharsBefore", super::WARICHU_BREAK_CHARS, 1.0),
                ("warichuCharsAfter", super::WARICHU_BREAK_CHARS, 1.0),
            ];
            for (key, range, default) in whole {
                if let Some(old) = attrs.get_mut(key)
                    && old.is_number()
                    && old.as_u64().is_none_or(|v| !range.contains(&u8::try_from(v).unwrap_or(u8::MAX)))
                {
                    let (lo, hi) = (*range.start(), *range.end());
                    let v = old.as_f64().filter(|v| v.is_finite()).map_or(default, |v| v.round().clamp(f64::from(lo), f64::from(hi)));
                    // Within the range's u8 bounds after the clamp, so the cast keeps the value.
                    *old = (v as u8).into();
                }
            }
            // JSON holds an infinite miter limit as null, which type reads as the largest one.
            if let Some(limit) = attrs.get_mut("stroke_miter_limit")
                && limit.is_null()
            {
                *limit = (*super::CHAR_MITER_LIMIT.end()).into();
            }
            let kept = [
                ("warichuGap", Some(st.warichu_gap)),
                ("warichuScale", Some(st.warichu_scale)),
                ("size", Some(st.size)),
                ("h_scale", Some(st.h_scale)),
                ("v_scale", Some(st.v_scale)),
                ("baseline_shift", Some(st.baseline_shift)),
                ("tcyUpDown", Some(st.tcy_up_down)),
                ("tcyLeftRight", Some(st.tcy_left_right)),
                ("akiLeft", Some(st.aki_left)),
                ("akiRight", Some(st.aki_right)),
                ("tsume", Some(st.tsume)),
                ("diacriticHorizontal", Some(st.diacritic_horizontal)),
                ("diacriticVertical", Some(st.diacritic_vertical)),
                ("leading", st.leading),
            ];
            for (k, v) in kept.into_iter().chain(opacities.into_iter().filter(|(_, v)| v.is_some())) {
                if let Some(old) = attrs.get_mut(k)
                    && old.is_number()
                    && old.as_f64() != v
                {
                    *old = v.into();
                }
            }
        }
        for def in self.para_styles.iter_mut() {
            for k in ["left_indent", "right_indent", "first_line_indent", "space_before", "space_after"] {
                if let Some(v) = def.attrs.get_mut(k)
                    && let Some(x) = v.as_f64()
                    && x.abs() > crate::MAX_COORD
                {
                    *v = x.clamp(-crate::MAX_COORD, crate::MAX_COORD).into();
                }
            }
            for t in def.attrs.get_mut("tabs").and_then(serde_json::Value::as_array_mut).into_iter().flatten() {
                if let Some(v) = t.get_mut("position")
                    && let Some(x) = v.as_f64()
                    && !(0.0..=100_000.0).contains(&x)
                {
                    *v = x.clamp(0.0, 100_000.0).into();
                }
            }
        }
    }
}

/// Place a gradient fitted to `from` where it is on that box, when fitting it to `to`, the box after
/// the art is mapped through `a`, would not give the placement mapped through `a`. A horizontal or
/// vertical linear fill fits again to the same placement, and stays fitted.
fn pin_fitted_gradient(paint: &mut Paint, from: Rect, to: Rect, a: Affine) {
    let Paint::Gradient(g) = paint else { return };
    let kind = g.gradient.kind;
    if g.is_positioned() || kind == GradientKind::Contour {
        return;
    }
    let tol = 1e-9 * to.width().max(to.height());
    if !tol.is_finite() || tol <= 0.0 {
        return;
    }
    let near = |p: Point, q: Point| p.distance(q) <= tol;
    let refits = if kind == GradientKind::Freeform {
        let (was, now) = (g.freeform_on(from), g.freeform_on(to));
        was.points.len() == now.points.len() && was.points.iter().zip(&now.points).all(|(p, q)| near(a * p.at, q.at))
    } else {
        let (mut mapped, fitted) = (g.resolve(from), g.resolve(to));
        mapped.transform(a, kind);
        near(mapped.start, fitted.start) && near(mapped.end, fitted.end) && (mapped.aspect - fitted.aspect).abs() <= 1e-9
    };
    if !refits {
        g.pin(from);
    }
}

/// `style`, just scaled, with its lengths without the noise of the multiplication
/// ([`round_drawn_length`]).
fn tidied(mut style: CharStyle) -> CharStyle {
    style.leading = style.leading.map(round_drawn_length);
    for v in [&mut style.size, &mut style.baseline_shift, &mut style.stroke_width] {
        *v = round_drawn_length(*v);
    }
    style
}

/// A distance remains uniform only when the scale taken out of the transform is uniform.
fn scale_contour(paint: &mut Paint, sx: f64, sy: f64) -> Result<(), &'static str> {
    let Paint::Gradient(g) = paint else { return Ok(()) };
    let Some(mut contour) = g.contour() else { return Ok(()) };
    if g.has_only_transparent_stops() {
        return Ok(());
    }
    if (sx / sy - 1.0).abs() > 1e-12 {
        return Err("Uneven scaling would change the appearance of a character contour.");
    }
    if !contour.valid() {
        return Err("The character contour distance is outside the supported range.");
    }
    contour.distance *= sy;
    if !contour.valid() {
        return Err("The scaled character contour distance would be outside the supported range.");
    }
    g.contour = Some(contour);
    Ok(())
}

/// The box around the projection through `h` of `corners`, each with margins of `grow` around it on the
/// flat page. `None` when one does not project in front of the viewer.
fn box_through(corners: [Point; 4], h: &craft_geom::Homography, grow: Vec2) -> Option<Rect> {
    let [a, b, c, d] = corners.map(|p| h.map_rect_bbox(Rect::from_points(p, p).inflate(grow.x, grow.y)));
    Some(a?.union(b?).union(c?).union(d?))
}

/// `path.transformed(xf).bounds()`, measured segment by segment without copying the path. As there, a
/// subpath of one anchor counts as that anchor's point.
fn transformed_bounds(path: &PathData, xf: Affine) -> Option<Rect> {
    let of_subpath = |sp: &craft_geom::SubPath| {
        let segments = (0..sp.segment_count()).map(|i| {
            let c = xf * sp.segment(i);
            // A segment whose transformed handles lie on its anchors is a line (`SubPath::segment_is_line`).
            let line = c.p1.distance(c.p0) <= craft_geom::EPS && c.p2.distance(c.p3) <= craft_geom::EPS;
            craft_geom::path::segment_bounds(if line { kurbo::Line::new(c.p0, c.p3).into() } else { c.into() })
        });
        segments.reduce(|a, b| a.union(b)).or_else(|| sp.anchors.first().map(|a| Rect::from_points(xf * a.p, xf * a.p)))
    };
    path.subpaths.iter().filter_map(of_subpath).reduce(|a, b| a.union(b))
}

/// Does `xf` keep angles and scale every direction alike, without flattening? The canvas paints
/// character strokes as strokes only under such a transform, and outlines them otherwise
/// (`paint_type_piece` in the effects crate).
pub(crate) fn is_similarity(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let tol = 1e-9 * x.max(y);
    x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && (x - y).abs() <= tol && (a * c + b * d).abs() <= tol * x.max(y)
}
