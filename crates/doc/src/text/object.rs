use super::area::{AreaOptions, PathAlign, PathEffect};
use super::char_style::CharStyle;
use super::file_fonts::{FileFont, MAX_FILE_FONTS, text_hash};
use super::para_style::{JustificationOptions, ParaStyle};
use super::runs::{RubySpan, TextKind, TextRun, TypeAntiAlias, move_anchors, reverse_from_end};
use super::tabs_lists::{ListCounts, ParaList};
use super::{Affine, PathData, Point, Rect, TextObject, TextStyleScale, Vec2};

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

    /// Bakes the object's scale ([`style_scale`]) into character attributes and removes that
    /// scale from `xf`, so panels show document-point sizes without a separate transform factor.
    /// Returns `false` when there is nothing to bake (identity scale or an unrepresentable
    /// transform).
    ///
    /// Type on a path bakes only the uniform part of the scale (the vertical one) and keeps any
    /// stretch in `xf`: its brackets and glyphs sit at fractions of the path's length, which a
    /// non-uniform scale of the path would move, and a uniform one keeps.
    pub fn scale_text_attributes(&mut self) -> bool {
        let Some(mut scale) = self.style_scale() else { return false };
        let [a, b, c, d, _, _] = self.xf.as_coeffs();
        let (mut sx, sy) = (a.hypot(b), c.hypot(d));
        if sx <= 1e-12 || sy <= 1e-12 {
            return false;
        }
        // A nonuniform bake would turn a stretched live corner into a different circular cut.
        // Keep that stretch in the transform, as type on a path does for its bracket positions.
        if matches!(self.kind, TextKind::OnPath { .. }) || (matches!(self.kind, TextKind::Area { .. }) && self.frame_corners.is_some()) {
            scale.horizontal = 1.0;
            sx = sy;
        }
        if (scale.points - 1.0).abs() <= 1e-12 && (scale.horizontal - 1.0).abs() <= 1e-12 {
            return false;
        }
        let mut baked = Vec::with_capacity(self.runs.len());
        for run in &self.runs {
            let Some(eff) = Self::scaled_char_style(&run.style, scale) else { return false };
            baked.push(eff);
        }
        for (run, style) in self.runs.iter_mut().zip(baked) {
            run.style = style;
        }
        // Character strokes are drawn in text space: widen them by the vertical scale we remove.
        self.scale_char_strokes(1.0 / sy);
        self.xf *= Affine::scale_non_uniform(1.0 / sx, 1.0 / sy);
        // An area's frame and a path type's path are drawn through `xf` too: give them the scale
        // `xf` loses, so the frame (and so the line breaks) and the path stay where they were.
        let grow = Affine::scale_non_uniform(sx, sy);
        match &mut self.kind {
            TextKind::Area { frame } => {
                if let Some(live) = self.frame_corners.as_deref_mut() {
                    if let crate::LiveShape::Rectangle { xf, .. } = live {
                        // Keep a rectangle's existing stretch in its transform while the uniform
                        // attribute bake is composed into it. `transform` would fold that stretch
                        // into the rectangle dimensions and change legacy stretched corner arcs.
                        *xf = grow * *xf;
                    } else {
                        live.transform(grow);
                    }
                    *frame = live.to_path();
                } else {
                    frame.transform(grow);
                }
            }
            TextKind::OnPath { path, .. } => path.transform(grow),
            TextKind::Point => {}
        }
        self.cached_bounds = None;
        self.cached_baselines.clear();
        self.cached_ink = None;
        true
    }

    pub fn point(origin: Point, text: &str, style: CharStyle) -> Self {
        Self {
            frame_corners: None,
            vertical: false,
            kind: TextKind::Point,
            xf: Affine::translate(origin.to_vec2()),
            runs: vec![TextRun::new(text, style)],
            ruby: Vec::new(),
            para: ParaStyle::default(),
            paras: Vec::new(),
            first_para_continues: false,
            first_para_lead: None,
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
            list_count: 0,
            file_fonts: None,
            list_level_counts: Vec::new(),
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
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
    pub fn plain_text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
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
    pub fn bounds(&self) -> Option<Rect> {
        match &self.kind {
            TextKind::Area { frame } => frame.bounds().map(|b| self.xf.transform_rect_bbox(b)),
            TextKind::OnPath { path, .. } => path.bounds().map(|b| self.xf.transform_rect_bbox(b)),
            TextKind::Point => Some(self.xf.transform_rect_bbox(self.cached_bounds.unwrap_or_else(|| self.estimate_bounds()))),
        }
    }
    /// The cached ink of the glyphs in text space ([`Self::cached_ink`]): `Some(None)` when nothing
    /// draws, and `None` when it was not measured with the current `cached_bounds`.
    pub fn ink(&self) -> Option<Option<Rect>> {
        let (bounds, ink) = self.cached_ink?;
        (self.cached_bounds == Some(bounds)).then_some(ink)
    }
    /// How far the characters' strokes paint past their glyphs, in document space: they scale
    /// with the type.
    pub fn char_stroke_outset(&self) -> f64 {
        let k = crate::node::Scaling::factor(self.xf).unwrap_or(1.0);
        self.runs.iter().map(|r| r.style.stroke_outset()).fold(0.0, f64::max) * k
    }
    /// How far the characters' strokes can paint past their glyphs, their miter spikes and square
    /// caps included ([`StrokeLayer::reach`]), in document space: what a change of the type must
    /// redraw. They stretch with the type, so this is as far as its transform takes them on either
    /// axis. The visual bounds take [`Self::char_stroke_outset`].
    pub fn char_stroke_reach(&self) -> f64 {
        let reach = self.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.style.stroke_layer().reach()).fold(0.0, f64::max);
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        reach * (a.abs() + c.abs()).max(b.abs() + d.abs())
    }
    pub fn transform(&mut self, a: Affine) {
        self.xf = a * self.xf;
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
        true
    }
    /// Area type's frame (the type area) in document space; None for other type.
    pub fn area_frame(&self) -> Option<PathData> {
        match &self.kind {
            TextKind::Area { frame } => Some(frame.transformed(self.xf)),
            _ => None,
        }
    }
    /// Reshape area type's frame by `a`, a document-space transform, keeping the type at its size
    /// (a bounding-box resize: the text reflows, it isn't scaled). False, changing nothing, for
    /// other type, a degenerate `xf` or a frame that would not be finite.
    pub fn transform_area(&mut self, a: Affine) -> bool {
        let xf = self.xf;
        if !xf.determinant().is_finite() || xf.determinant().abs() < 1e-12 {
            return false;
        }
        self.transform_area_local(xf.inverse() * a * xf)
    }

    /// Reshape area type's frame by `a` in text-local space. This keeps Auto Height independent
    /// of the object's transform, which need not be invertible for a local frame resize.
    pub fn transform_area_local(&mut self, a: Affine) -> bool {
        if a.as_coeffs()[..4] == [1.0, 0.0, 0.0, 1.0]
            && let Some(crate::LiveShape::Rectangle { xf, .. }) = self.frame_corners.as_deref_mut()
            && let TextKind::Area { frame } = &mut self.kind
        {
            let mut next = frame.clone();
            next.transform(a);
            if !next.anchors().all(|(_, _, p)| p.p.is_finite() && p.h_in.is_finite() && p.h_out.is_finite()) {
                return false;
            }
            *xf = a * *xf;
            *frame = next;
            return true;
        }
        if let TextKind::Area { frame } = &self.kind
            && let Some(live) = &self.frame_corners
        {
            let mut next = frame.clone();
            let mut corners = Some(live.clone());
            let anchors = frame.anchors().map(|(si, ai, _)| (si, ai)).collect();
            if crate::edit_corner_anchors(&mut next, &mut corners, &anchors, |base, _| base.transform(a)).is_some()
                && next.anchors().all(|(_, _, p)| p.p.is_finite() && p.h_in.is_finite() && p.h_out.is_finite())
            {
                self.kind = TextKind::Area { frame: next };
                self.frame_corners = corners;
                return true;
            }
        }
        if let TextKind::Area { frame } = &self.kind {
            let (next, corners) = if let Some(live) = &self.frame_corners
                && let Some(lc) = crate::LiveCorners::new(frame, Some(live.as_ref()))
            {
                let mut base = lc.base.transformed(lc.xf);
                base.transform(a);
                let count = base.anchor_count();
                let live = crate::LiveShape::Path {
                    base,
                    radii: (0..count).map(|i| lc.radius(i)).collect(),
                    kinds: (0..count).map(|i| lc.kind(i)).collect(),
                    radii_relative: lc.radii_relative(),
                };
                (live.to_path(), Some(Box::new(live)))
            } else {
                let mut next = frame.clone();
                next.transform(a);
                (next, None)
            };
            if next.anchors().all(|(_, _, p)| p.p.is_finite() && p.h_in.is_finite() && p.h_out.is_finite()) {
                self.kind = TextKind::Area { frame: next };
                if corners.is_some() {
                    self.frame_corners = corners;
                } else {
                    self.frame_corners = None;
                }
                return true;
            }
            return false;
        }
        false
    }
    /// Move anchors `refs` (subpath, anchor) of area type's frame by `d` in document space, with
    /// their handles (a Direct Selection drag of a frame corner or edge). False, changing
    /// nothing, when an anchor doesn't exist, or as [`Self::transform_area`].
    pub fn move_area_anchors(&mut self, refs: &[(usize, usize)], d: Vec2) -> bool {
        if d == Vec2::ZERO {
            return self.reshape_area(|frame, to_text| move_anchors(frame, to_text, refs, d));
        }
        if let TextKind::Area { frame } = &self.kind
            && let Some(live) = &self.frame_corners
            && self.xf.determinant().is_finite()
            && self.xf.determinant().abs() >= 1e-12
        {
            if !refs.iter().all(|&(si, ai)| frame.subpaths.get(si).is_some_and(|sp| ai < sp.anchors.len())) {
                return false;
            }
            let mut next = frame.clone();
            let mut corners = Some(live.clone());
            let selected = refs.iter().copied().collect();
            let mut moved = false;
            if crate::edit_corner_anchors(&mut next, &mut corners, &selected, |base, selected| {
                let refs: Vec<_> = selected.iter().copied().collect();
                moved = move_anchors(base, self.xf.inverse(), &refs, d);
            })
            .is_some()
            {
                if !moved || !next.anchors().all(|(_, _, a)| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
                    return false;
                }
                self.kind = TextKind::Area { frame: next };
                self.frame_corners = corners;
                return true;
            }
            // A stored but uncut shape (including dormant chamfer kinds) has no drawn cut
            // anchors for `edit_corner_anchors` to rebuild. Move its mapped base anchors directly
            // so the live metadata and dormant kinds survive.
            if let Some(lc) = crate::LiveCorners::new(frame, Some(live.as_ref()))
                && !lc.is_cut()
            {
                let mut base = lc.base.transformed(lc.xf);
                let mut base_refs = Vec::with_capacity(base.anchor_count());
                for (bsi, sp) in base.subpaths.iter().enumerate() {
                    base_refs.extend((0..sp.anchors.len()).map(|bai| (bsi, bai)));
                }
                let mut mapped = Vec::with_capacity(refs.len());
                for &(si, ai) in refs {
                    let Some(source) = lc.sources().get(si).and_then(|sp| sp.get(ai)).copied() else { return false };
                    let Some(&source_ref) = base_refs.get(source) else { return false };
                    mapped.push(source_ref);
                }
                if !move_anchors(&mut base, self.xf.inverse(), &mapped, d) {
                    return false;
                }
                let count = base.anchor_count();
                let next = crate::LiveShape::Path {
                    base,
                    radii: (0..count).map(|i| lc.radius(i)).collect(),
                    kinds: (0..count).map(|i| lc.kind(i)).collect(),
                    radii_relative: lc.radii_relative(),
                };
                let path = next.to_path();
                if !path.anchors().all(|(_, _, a)| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
                    return false;
                }
                self.kind = TextKind::Area { frame: path };
                self.frame_corners = Some(Box::new(next));
                return true;
            }
        }
        self.reshape_area(|frame, to_text| move_anchors(frame, to_text, refs, d))
    }
    /// Set a drawn handle of an area frame in document space, retaining the other live corners.
    pub fn set_area_handle(&mut self, anchor: (usize, usize), out: bool, pos: Point, at: Option<Point>, independent: bool, symmetric: bool) -> bool {
        self.set_area_handle_with_mapping(anchor, (out, pos), at, independent, symmetric, &mut None)
    }

    /// [`Self::set_area_handle`] with original corner identities for selection remapping.
    pub fn set_area_handle_with_mapping(
        &mut self,
        (si, ai): (usize, usize),
        (out, pos): (bool, Point),
        at: Option<Point>,
        independent: bool,
        symmetric: bool,
        mapping: &mut Option<Vec<Vec<usize>>>,
    ) -> bool {
        *mapping = None;
        let xf = self.xf;
        if let TextKind::Area { frame } = &self.kind
            && let Some(live) = &self.frame_corners
            && xf.determinant().is_finite()
            && xf.determinant().abs() >= 1e-12
            && crate::LiveCorners::new(frame, Some(live.as_ref())).is_some_and(|lc| lc.is_cut())
        {
            let mut next = frame.transformed(xf);
            let has_opposite = next.subpaths.get(si).is_some_and(|sp| sp.has_segment(ai, !out));
            let Some(anchor) = next.anchor_mut(si, ai) else { return false };
            if let Some(at) = at {
                anchor.translate(at - anchor.p);
            }
            anchor.set_handle(out, pos, independent);
            if symmetric && !independent && has_opposite {
                let opposite = anchor.p - (pos - anchor.p);
                if out { anchor.h_in = opposite } else { anchor.h_out = opposite }
            }
            return self.replace_anchor_path(&next, mapping);
        }
        false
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
    /// Replace a text baseline in document space while preserving its bracket fractions.
    pub fn set_type_path(&mut self, path: &PathData) -> bool {
        matches!(self.kind, TextKind::OnPath { .. }) && self.set_anchor_path(path)
    }
    /// Replace an area frame or text baseline with `path` in document space. Path type keeps its brackets'
    /// fractions of the path. False, changing nothing, for other type, a degenerate `xf` or a path
    /// that would not be finite.
    pub fn set_anchor_path(&mut self, path: &PathData) -> bool {
        self.set_anchor_path_with_mapping(path, &mut None)
    }
    /// Replace an anchor path, also returning each new drawn anchor's original live-corner
    /// source when the edit materializes or recuts corners. Callers use this to preserve picks.
    pub fn set_anchor_path_with_mapping(&mut self, path: &PathData, mapping: &mut Option<Vec<Vec<usize>>>) -> bool {
        self.replace_anchor_path(path, mapping)
    }

    fn replace_anchor_path(&mut self, path: &PathData, mapping: &mut Option<Vec<Vec<usize>>>) -> bool {
        *mapping = None;
        if let TextKind::Area { frame } = &self.kind
            && let Some(live) = &self.frame_corners
            && self.xf.determinant().is_finite()
            && self.xf.determinant().abs() >= 1e-12
        {
            if crate::corners::uneven_rectangle(live) {
                return false;
            }
            let before = frame.clone();
            let before_in_document = before.transformed(self.xf);
            if before_in_document == *path {
                return true;
            }
            let after = path.transformed(self.xf.inverse());
            let same_shape = before.subpaths.len() == after.subpaths.len()
                && before.subpaths.iter().zip(&after.subpaths).all(|(a, b)| a.anchors.len() == b.anchors.len());
            if same_shape && let Some(lc) = crate::LiveCorners::new(&before, Some(live.as_ref())) {
                let mut base = lc.base.transformed(lc.xf);
                let base_anchor_count = base.anchor_count();
                let mut radii: Vec<_> = (0..base_anchor_count).map(|i| lc.radius(i)).collect();
                let mut kinds: Vec<_> = (0..base_anchor_count).map(|i| lc.kind(i)).collect();
                let mut sources = lc.sources().to_vec();
                // Saved live metadata and the drawn contour can come from inconsistent input.
                // Reject it before using drawn indices to address the source outline.
                if sources.len() != before.subpaths.len()
                    || sources
                        .iter()
                        .zip(&before.subpaths)
                        .any(|(refs, sp)| refs.len() != sp.anchors.len() || refs.iter().any(|source| *source >= base_anchor_count))
                {
                    return false;
                }
                let mut origins: Vec<_> = (0..base_anchor_count).collect();
                let mut expand = std::collections::BTreeSet::new();
                for (si, (old, new)) in before_in_document.subpaths.iter().zip(&path.subpaths).enumerate() {
                    for (ai, (a, b)) in old.anchors.iter().zip(&new.anchors).enumerate() {
                        if a != b {
                            expand.insert(sources[si][ai]);
                        }
                    }
                }
                let neighboring_handles =
                    LiveCornerEdit { base: &mut base, radii: &mut radii, kinds: &mut kinds, sources: &mut sources, origins: &mut origins }
                        .materialize_cuts(&before, &lc, expand);
                // Materialized drawn endpoints already include trimming from their neighboring
                // live corners. Preserve the adjacent side controls so a recut does not trim them
                // a second time.
                let mut base_refs = Vec::with_capacity(base.anchor_count());
                for (bsi, sp) in base.subpaths.iter().enumerate() {
                    base_refs.extend((0..sp.anchors.len()).map(|bai| (bsi, bai)));
                }
                let mut edited_handles = Vec::new();
                for (si, ai, out) in neighboring_handles {
                    if let (Some(&source), Some(drawn)) =
                        (sources.get(si).and_then(|refs| refs.get(ai)), after.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)))
                        && let Some(&(bsi, bai)) = base_refs.get(source)
                    {
                        edited_handles.push(((bsi, bai), out, if out { drawn.h_out } else { drawn.h_in }));
                    }
                }
                let before_closure = base.clone();
                let mut changed = false;
                for (si, (old_sp, new_sp)) in before.subpaths.iter().zip(&after.subpaths).enumerate() {
                    if old_sp.closed != new_sp.closed
                        && let Some(base_sp) = base.subpaths.get_mut(si)
                    {
                        base_sp.closed = new_sp.closed;
                        changed = true;
                    }
                    let Some((old_doc_sp, new_doc_sp)) = before_in_document.subpaths.get(si).zip(path.subpaths.get(si)) else { continue };
                    for (ai, ((old, new), (old_doc, new_doc))) in
                        old_sp.anchors.iter().zip(&new_sp.anchors).zip(old_doc_sp.anchors.iter().zip(&new_doc_sp.anchors)).enumerate()
                    {
                        // Compare in the same space as the supplied edit. Mapping a frame through
                        // its document transform and back can round unaffected anchors slightly;
                        // those round-off differences must not clear their live radii.
                        if old_doc == new_doc {
                            continue;
                        }
                        let Some(source) = sources.get(si).and_then(|s| s.get(ai)).copied() else { continue };
                        let Some(&(bsi, bai)) = base_refs.get(source) else { continue };
                        let Some(anchor) = base.anchor_mut(bsi, bai) else { continue };
                        // A handle on a drawn corner cannot be represented by recutting that same
                        // corner. Bake only the edited corner into the base; keep every other
                        // corner's editable radius and kind.
                        let delta = new.p - old.p;
                        let mut moved = *anchor;
                        moved.translate(delta);
                        let retracts_handles = new.kind == craft_geom::AnchorKind::Corner
                            && new.h_in == new.p
                            && new.h_out == new.p
                            && (new.h_in != old.h_in || new.h_out != old.h_out);
                        // Every edit targets the drawn endpoint, including a retraction.
                        moved.p = new.p;
                        if retracts_handles {
                            moved.retract();
                        } else if new.h_in != old.h_in || new.p != old.p {
                            moved.h_in = new.h_in;
                            edited_handles.push(((bsi, bai), false, new.h_in));
                        }
                        if !retracts_handles && (new.h_out != old.h_out || new.p != old.p) {
                            moved.h_out = new.h_out;
                            edited_handles.push(((bsi, bai), true, new.h_out));
                        }
                        moved.kind = new.kind;
                        *anchor = moved;
                        if let Some(radius) = radii.get_mut(source) {
                            *radius = 0.0;
                        }
                        changed = true;
                    }
                }
                if changed {
                    if lc.radii_relative() {
                        crate::rebase_relative_radii(&before_closure, &base, &mut radii);
                    }
                    let mut next = crate::LiveShape::Path { base, radii: std::mem::take(&mut radii), kinds, radii_relative: lc.radii_relative() };
                    if !preserve_live_handles(&mut next, &edited_handles) {
                        return false;
                    }
                    let path = next.to_path();
                    if !path.anchors().all(|(_, _, a)| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
                        return false;
                    }
                    let Some(corners) = crate::LiveCorners::new(&path, Some(&next)) else { return false };
                    let mapped = corners.sources().iter().map(|refs| refs.iter().map(|k| origins[*k]).collect()).collect();
                    let meaningful =
                        (0..corners.base.anchor_count()).any(|k| corners.radius(k) > 0.0 || corners.kind(k) != craft_geom::shapes::CornerKind::Round);
                    if let TextKind::Area { frame } = &mut self.kind {
                        *mapping = Some(mapped);
                        *frame = path;
                        self.frame_corners = meaningful.then(|| Box::new(next));
                        return true;
                    }
                }
            }
        }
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
    /// [`Self::reshape_area`] for the area frame or type on a path's path.
    fn reshape_local(&mut self, f: impl FnOnce(&mut PathData, Affine) -> bool) -> bool {
        let det = self.xf.determinant();
        if !det.is_finite() || det.abs() < 1e-12 {
            return false;
        }
        let to_text = self.xf.inverse();
        let (TextKind::Area { frame } | TextKind::OnPath { path: frame, .. }) = &mut self.kind else { return false };
        let mut next = frame.clone();
        if !f(&mut next, to_text) || !next.anchors().all(|(_, _, a)| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
            return false;
        }
        if *frame != next {
            *frame = next;
            self.frame_corners = None;
        }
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
    /// stops ([`ParaStyle::keep_spacing_in_range`]).
    pub fn keep_type_values_in_range(&mut self) {
        for r in &mut self.runs {
            r.style.keep_dimensions_in_range();
        }
        for p in self.para_styles_mut() {
            p.keep_spacing_in_range();
        }
    }

    /// Close every area contour, recutting its live base when present. Path text stays open.
    pub fn close_area_frame(&mut self) {
        let TextKind::Area { frame } = &mut self.kind else { return };
        if let Some(live) = self.frame_corners.as_deref_mut() {
            if let crate::LiveShape::Path { base, radii, radii_relative, .. } = live {
                let before = base.clone();
                for sp in &mut base.subpaths {
                    sp.closed = true;
                }
                if *radii_relative {
                    crate::rebase_relative_radii(&before, base, radii);
                }
            }
            *frame = live.to_path();
        } else {
            for sp in &mut frame.subpaths {
                sp.closed = true;
            }
        }
    }

    /// Close every area contour and update an open-contour source map to the recut layout.
    /// `mapping` is returned by [`Self::set_area_handle_with_mapping`] and its values remain the
    /// original corner identities, including both drawn anchors of a newly cut endpoint.
    pub fn close_area_frame_with_mapping(&mut self, mapping: &mut Option<Vec<Vec<usize>>>) {
        let origins = mapping.as_ref().and_then(|mapped| {
            let TextKind::Area { frame } = &self.kind else { return None };
            let live = self.frame_corners.as_deref()?;
            let corners = crate::LiveCorners::new(frame, Some(live))?;
            let mut origins = vec![None; corners.base.anchor_count()];
            for (drawn, original) in corners.sources().iter().zip(mapped) {
                for (&source, &identity) in drawn.iter().zip(original) {
                    if let Some(slot) = origins.get_mut(source) {
                        *slot = Some(identity);
                    }
                }
            }
            Some(origins)
        });
        self.close_area_frame();
        if let Some(origins) = origins
            && let TextKind::Area { frame } = &self.kind
            && let Some(live) = self.frame_corners.as_deref()
            && let Some(corners) = crate::LiveCorners::new(frame, Some(live))
        {
            *mapping = Some(
                corners
                    .sources()
                    .iter()
                    .map(|refs| refs.iter().map(|source| origins.get(*source).copied().flatten().unwrap_or(*source)).collect())
                    .collect(),
            );
        }
    }

    /// A file's drawn frame is authoritative. Keep editable metadata only when it draws that frame.
    pub fn discard_inconsistent_frame_corners(&mut self) {
        let Some(live) = self.frame_corners.as_deref() else { return };
        let matching = if let TextKind::Area { frame } = &self.kind {
            let generated = live.to_path();
            let near = |a: Point, b: Point| {
                [a.x, a.y]
                    .into_iter()
                    .zip([b.x, b.y])
                    .all(|(a, b)| a.is_finite() && b.is_finite() && (a - b).abs() <= 64.0 * f64::EPSILON * a.abs().max(b.abs()).max(1.0))
            };
            crate::LiveCorners::new(frame, Some(live)).is_some()
                && frame.subpaths.len() == generated.subpaths.len()
                && frame.subpaths.iter().zip(&generated.subpaths).all(|(a, b)| {
                    a.closed == b.closed
                        && a.anchors.len() == b.anchors.len()
                        && a.anchors
                            .iter()
                            .zip(&b.anchors)
                            .all(|(a, b)| a.kind == b.kind && near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
                })
        } else {
            false
        };
        if !matching {
            self.frame_corners = None;
        }
    }
}

/// The live shape data updated together while a text-frame cut is materialized.
struct LiveCornerEdit<'a> {
    base: &'a mut PathData,
    radii: &'a mut Vec<f64>,
    kinds: &'a mut Vec<craft_geom::shapes::CornerKind>,
    sources: &'a mut [Vec<usize>],
    origins: &'a mut Vec<usize>,
}

impl LiveCornerEdit<'_> {
    /// Materialize edited cuts and return adjacent side handles that a remaining live cut would
    /// trim again unless their drawn positions are preserved.
    fn materialize_cuts(
        &mut self,
        before: &PathData,
        lc: &crate::LiveCorners<'_>,
        expand: std::collections::BTreeSet<usize>,
    ) -> Vec<(usize, usize, bool)> {
        let Self { base, radii, kinds, sources, origins } = self;
        let original_counts: Vec<_> = base.subpaths.iter().map(|sp| sp.anchors.len()).collect();
        let mut neighboring_handles = Vec::new();
        // Clearing a cut's radius materializes the whole cut, even if just one of its endpoints
        // changed. Otherwise the unedited endpoint would disappear.
        for source in expand.into_iter().rev() {
            let mut first = 0;
            for (si, sp) in base.subpaths.iter_mut().enumerate() {
                if source < first + sp.anchors.len() {
                    let refs: Vec<_> = sources[si].iter().enumerate().filter_map(|(ai, k)| (*k == source).then_some(ai)).collect();
                    if refs.len() > 1 {
                        let local = source - first;
                        // Keep every drawn endpoint of this cut, in contour order. A cut at the first
                        // vertex wraps around the contour's start.
                        let mut refs = refs;
                        let wraps = refs.first() == Some(&0) && refs.last() == Some(&(before.subpaths[si].anchors.len() - 1));
                        if wraps {
                            refs.rotate_right(1);
                        }
                        // The first/last materialized endpoints carry the controls of their adjacent
                        // sides. Preserve sides that are still trimmed by a live neighboring corner.
                        let original_count = original_counts[si];
                        let previous = if sp.closed && local == 0 { original_count - 1 } else { local.saturating_sub(1) };
                        let next = (local + 1) % original_count;
                        if (sp.closed || local > 0)
                            && lc.radius(first + previous) > 0.0
                            && let Some(&ai) = refs.first()
                        {
                            neighboring_handles.push((si, ai, false));
                        }
                        if (sp.closed || local + 1 < original_count)
                            && lc.radius(first + next) > 0.0
                            && let Some(&ai) = refs.last()
                        {
                            neighboring_handles.push((si, ai, true));
                        }
                        let anchors: Vec<_> = refs.iter().map(|ai| before.subpaths[si].anchors[*ai]).collect();
                        let extra = anchors.len() - 1;
                        sp.anchors.splice(local..=local, anchors);
                        origins.splice(source..=source, vec![origins[source]; extra + 1]);
                        radii.splice(source..=source, vec![0.0; extra + 1]);
                        kinds.splice(source..=source, vec![lc.kind(source); extra + 1]);
                        for from in sources.iter_mut() {
                            for k in from {
                                if *k > source {
                                    *k += extra;
                                }
                            }
                        }
                        for (offset, ai) in refs.into_iter().enumerate() {
                            sources[si][ai] = source + offset;
                        }
                        if wraps {
                            // Keep the drawn contour's start at its original endpoint. The other
                            // endpoint belongs at the end of this subpath.
                            let len = sp.anchors.len();
                            sp.anchors.rotate_left(1);
                            origins[first..first + len].rotate_left(1);
                            radii[first..first + len].rotate_left(1);
                            kinds[first..first + len].rotate_left(1);
                            for k in &mut sources[si] {
                                *k = first + (*k - first + len - 1) % len;
                            }
                        }
                    }
                    break;
                }
                first += sp.anchors.len();
            }
        }
        neighboring_handles
    }
}

/// Keep a handle edit on a formerly cut anchor at the same drawn position when a neighboring
/// live corner trims the segment. `cut_corners` shortens that cubic segment, scaling the selected
/// control handle toward the anchor; invert that scaling on the uncut base until the regenerated
/// frame retains the requested handle.
fn preserve_live_handles(live: &mut crate::LiveShape, edited_handles: &[((usize, usize), bool, Point)]) -> bool {
    let mut handles_fit = edited_handles.is_empty();
    for _ in 0..12 {
        for &(anchor, out, handle) in edited_handles {
            if !preserve_live_handle(live, anchor, out, handle) {
                return false;
            }
        }
        let drawn = live.to_path();
        let Some(corners) = crate::LiveCorners::new(&drawn, Some(live)) else { return false };
        handles_fit = edited_handles.iter().all(|&(anchor, out, target)| {
            corners
                .drawn_anchor(anchor)
                .and_then(|(si, ai)| drawn.subpaths.get(si)?.anchors.get(ai))
                .is_some_and(|a| (if out { a.h_out } else { a.h_in }).distance(target) <= 1e-6)
        });
        if handles_fit {
            break;
        }
    }
    handles_fit
}

fn preserve_live_handle(live: &mut crate::LiveShape, (si, ai): (usize, usize), out: bool, target: Point) -> bool {
    let source = match live {
        crate::LiveShape::Path { base, .. } => {
            let Some(sp) = base.subpaths.get(si) else { return false };
            base.subpaths.get(..si).map_or(0, |before| before.iter().map(|sp| sp.anchors.len()).sum::<usize>()) + ai.min(sp.anchors.len())
        }
        _ => return false,
    };
    for _ in 0..12 {
        let path = live.to_path();
        let Some(corners) = crate::LiveCorners::new(&path, Some(live)) else { return false };
        let Some(drawn_index) = corners.sources().get(si).and_then(|anchors| anchors.iter().position(|&i| i == source)) else { return false };
        let Some(drawn) = path.subpaths.get(si).and_then(|sp| sp.anchors.get(drawn_index)) else { return false };
        let actual = if out { drawn.h_out } else { drawn.h_in };
        if actual.distance(target) <= 1e-8 {
            return true;
        }
        let crate::LiveShape::Path { base, .. } = live else { return false };
        let Some(anchor) = base.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)) else { return false };
        let (origin, handle) = (anchor.p, if out { anchor.h_out } else { anchor.h_in });
        let delta = Vec2::new(handle.x - origin.x, handle.y - origin.y);
        let denominator = delta.hypot2();
        if !denominator.is_finite() || denominator <= 1e-18 {
            return false;
        }
        let actual_delta = Vec2::new(actual.x - origin.x, actual.y - origin.y);
        let fraction = actual_delta.dot(delta) / denominator;
        if !fraction.is_finite() || fraction <= 1e-9 {
            return false;
        }
        let adjusted = Point::new(origin.x + (target.x - origin.x) / fraction, origin.y + (target.y - origin.y) / fraction);
        if !adjusted.is_finite() {
            return false;
        }
        let Some(anchor) = base.anchor_mut(si, ai) else { return false };
        if out {
            anchor.h_out = adjusted;
        } else {
            anchor.h_in = adjusted;
        }
    }
    let path = live.to_path();
    let Some(corners) = crate::LiveCorners::new(&path, Some(live)) else { return false };
    corners
        .sources()
        .get(si)
        .and_then(|anchors| anchors.iter().position(|&i| i == source))
        .and_then(|index| path.subpaths.get(si)?.anchors.get(index))
        .is_some_and(|anchor| (if out { anchor.h_out } else { anchor.h_in }).distance(target) <= 1e-6)
}

impl crate::Document {
    /// Keeps the character dimensions, indents, paragraph spacing and tab stops in range
    /// ([`TextObject::keep_type_values_in_range`]) in the type of the layers, symbols, graph
    /// designs, pattern swatches and the pattern definition that pattern editing's Cancel puts
    /// back (opacity-mask art included), and the same attributes of the character and paragraph
    /// styles. It recurses through the art: call it on a document no deeper than
    /// [`crate::depth::MAX_DEPTH`].
    pub fn keep_type_values_in_range(&mut self) {
        let mut fix = |n: &mut crate::Node| {
            if let crate::NodeKind::Text(t) = &mut n.kind {
                t.discard_inconsistent_frame_corners();
                t.keep_type_values_in_range();
            }
        };
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()));
        for root in roots {
            crate::placed_document::each_mut(std::sync::Arc::make_mut(root), &mut fix);
        }
        // Styles store the attributes they set by their serialized names (a number, or null for
        // Auto leading); a number is rewritten only when it changes.
        for def in self.char_styles.iter_mut() {
            let num = |k: &str| def.attrs.get(k).and_then(serde_json::Value::as_f64);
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
            st.keep_dimensions_in_range();
            // Lines is a whole number: a stored number outside the range, or with a fraction,
            // becomes the nearest whole number within it.
            if let Some(old) = def.attrs.get_mut("warichuLines")
                && old.is_number()
                && old.as_u64().is_none_or(|v| !super::WARICHU_LINES.contains(&u8::try_from(v).unwrap_or(u8::MAX)))
            {
                let (lo, hi) = (*super::WARICHU_LINES.start(), *super::WARICHU_LINES.end());
                let v = old.as_f64().filter(|v| v.is_finite()).map_or(2.0, |v| v.round().clamp(f64::from(lo), f64::from(hi)));
                // Within 1..6 after the clamp, so the cast keeps the value.
                *old = (v as u8).into();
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
            for (k, v) in kept {
                if let Some(old) = def.attrs.get_mut(k)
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

    /// Clamps the ruby spans of the type in the layers, symbols, graph designs, pattern swatches
    /// and the pattern definition that pattern editing's Cancel puts back (opacity-mask art
    /// included) to their text ([`TextObject::normalize_ruby`]). Loaded files and edits carry
    /// ranges from outside: a range past the text, an inverted one or an empty reading would lay
    /// out nothing. It recurses through the art: call it on a document no deeper than
    /// [`crate::depth::MAX_DEPTH`].
    pub fn fix_ruby(&mut self) {
        let mut fix = |n: &mut crate::Node| {
            if let crate::NodeKind::Text(t) = &mut n.kind {
                t.normalize_ruby();
            }
        };
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()));
        for root in roots {
            crate::placed_document::each_mut(std::sync::Arc::make_mut(root), &mut fix);
        }
    }
}
