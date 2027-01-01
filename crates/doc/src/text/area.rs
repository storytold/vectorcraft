use super::para_style::FirstBaseline;
use super::{Deserialize, PathData, Serialize};

/// Area Type Options "Align" (vertical): where the lines of each row/column sit in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerticalAlign {
    /// Lines start at the top of the cell (the default).
    #[default]
    Top,
    /// The block of lines is centred in the cell.
    Center,
    /// The last line's descent touches the cell bottom.
    Bottom,
    /// The first line stays at the top, the last one moves to the bottom and the space left over
    /// is shared equally between the lines (no paragraph spacing limit).
    Justify,
}

impl VerticalAlign {
    pub const ALL: [VerticalAlign; 4] = [VerticalAlign::Top, VerticalAlign::Center, VerticalAlign::Bottom, VerticalAlign::Justify];
    pub fn id(self) -> &'static str {
        match self {
            VerticalAlign::Top => "top",
            VerticalAlign::Center => "center",
            VerticalAlign::Bottom => "bottom",
            VerticalAlign::Justify => "justify",
        }
    }
}

/// How [`AreaOptions::first_baseline`] measures an Ascent and an Em Box Height. The other options
/// are the same with either measure, and vertical type always has the font's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirstBaselineMeasure {
    /// By the font's vertical metrics. Ascent is the font's ascent. Em Box Height is the top of a
    /// box one em tall at the center of an ideograph's cell in the font's vertical metrics, or 0.88 em
    /// in a font without such a cell. Type that names no measure has
    /// this one.
    #[default]
    Font,
    /// By the font's letters. Ascent is the top of the letter d, whether or not the line has one, or
    /// the font's ascent in a font without the letter. Em Box Height is the top of the same box
    /// in an ideograph's cell. In a font without such a cell it is the top of the em box that the font's baseline table
    /// or, in a Chinese, Japanese or Korean font, its metrics and ideographs give. In any other font it
    /// is half the sum of one em and the cap height, or 0.88 em when the font gives none of these. New
    /// area type has this one.
    Letters,
}

/// How much lower the file that area type came from sets its lines than the First Baseline and the
/// vertical alignment of its [`AreaOptions`] set them here (below 0: higher). Each distance is a
/// share of the ascent of the first line in each row/column, so it grows and shrinks with the type.
/// [`super::TextObject::lines_lower`] gives the shares in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LineShift {
    /// The First Baseline the distances were measured with.
    pub first_baseline: FirstBaseline,
    /// The measure that First Baseline had ([`AreaOptions::measure`]); the font's is left out when
    /// saved.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub first_baseline_measure: FirstBaselineMeasure,
    /// The vertical alignment the distances were measured with.
    pub vertical_align: VerticalAlign,
    /// The first line's distance. All lines move by it, except with Justify.
    #[serde(deserialize_with = "de_share", skip_serializing_if = "crate::skip::is_default")]
    pub first: f64,
    /// With Justify, the last line's distance from where the alignment puts it. The lines between the
    /// two move by their part of both. 0 with the other alignments.
    #[serde(deserialize_with = "de_share", skip_serializing_if = "crate::skip::is_default")]
    pub last: f64,
}

impl LineShift {
    /// The largest share, up or down. One past it is read as 0.
    pub const MAX: f64 = 1.0;
}

/// A share of [`LineShift`], 0 in place of one past [`LineShift::MAX`].
fn de_share<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let share = f64::deserialize(d)?;
    Ok(if share.abs() <= LineShift::MAX { share } else { 0.0 })
}

/// Area Type Options › Text Flow: the order text fills the cells of area type with several rows
/// and columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextFlow {
    /// Down each column's rows, then on to the next column (the default, and what a document
    /// from before the option reads as).
    #[default]
    Columns,
    /// Across each row's columns, then on to the next row.
    Rows,
}

/// Text Wrap Options of a wrap object (Object → Text Wrap).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextWrap {
    /// Distance kept between the text and the object, in points (Illustrator's default 6 pt).
    pub offset: f64,
    /// Invert Wrap: text flows inside the object instead of around it.
    pub invert: bool,
}

impl Default for TextWrap {
    fn default() -> Self {
        Self { offset: 6.0, invert: false }
    }
}

/// A resolved wrap shape on an area text object: the outline of a wrap object in text space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WrapShape {
    pub path: PathData,
    /// Subpath boundaries between independent group members. A compound path keeps its
    /// contours together, so holes use even-odd filling within that member.
    #[serde(default, rename = "memberEnds", skip_serializing_if = "Vec::is_empty")]
    pub member_ends: Vec<usize>,
    #[serde(flatten)]
    pub wrap: TextWrap,
}

impl WrapShape {
    /// The members of a group, if the saved boundaries describe a valid partition.
    pub fn group_members(&self) -> Option<impl Iterator<Item = &[craft_geom::SubPath]> + Clone + '_> {
        let end = self.path.subpaths.len();
        if self.member_ends.first().is_none_or(|&first| first == 0)
            || self.member_ends.last().is_some_and(|&last| last >= end)
            || self.member_ends.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return None;
        }
        let starts = std::iter::once(0).chain(self.member_ends.iter().copied());
        let ends = self.member_ends.iter().copied().chain(std::iter::once(end));
        Some(starts.zip(ends).map(move |(start, end)| &self.path.subpaths[start..end]))
    }

    /// A common boundary for the members' filled areas, including their remaining holes.
    pub fn unite_members(members: &[PathData]) -> Result<PathData, craft_pathops::PathOpsError> {
        let paths: Vec<_> = members.iter().map(|member| (member, craft_geom::FillRule::EvenOdd)).collect();
        craft_pathops::try_unite_all(&paths)
    }
}

/// Type on a Path effect: how each glyph is oriented on the path (Type → Type on a Path).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathEffect {
    /// Glyphs rotate with the path (the default).
    #[default]
    Rainbow,
    /// Vertical edges stay vertical; the baseline follows the path.
    Skew,
    /// Horizontal edges stay horizontal. Vertical edges are perpendicular to the path.
    /// In a joining script, each word stands as one block with the middle of its baseline on the path.
    #[serde(rename = "3dRibbon")]
    Ribbon3d,
    /// Glyphs stay upright with the left end of each baseline on the path.
    /// In a joining script, each word stands as one block with the middle of its baseline on the path.
    StairStep,
    /// The middle of the glyph's baseline sits on the path. Its vertical edges point at the path's center.
    /// A glyph that does not join stands as with Rainbow when the middle of its baseline is at the
    /// center or the line from the center runs along the path or nearly so.
    /// In horizontal type, a joined letter bends along the path, as with Rainbow and Skew. Its
    /// vertical edges point at the center all along the letter. They stand across the path where it
    /// runs straight through the center and lie along the path where a curve passes through the center.
    Gravity,
}

impl PathEffect {
    pub const ALL: [PathEffect; 5] = [PathEffect::Rainbow, PathEffect::Skew, PathEffect::Ribbon3d, PathEffect::StairStep, PathEffect::Gravity];
    pub fn id(self) -> &'static str {
        match self {
            PathEffect::Rainbow => "rainbow",
            PathEffect::Skew => "skew",
            PathEffect::Ribbon3d => "3dRibbon",
            PathEffect::StairStep => "stairStep",
            PathEffect::Gravity => "gravity",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        let k = s.to_ascii_lowercase().replace([' ', '-', '_'], "");
        Self::ALL.into_iter().find(|e| e.id().to_ascii_lowercase() == k || (k == "ribbon3d" && *e == PathEffect::Ribbon3d))
    }
}

/// Type on a Path Options › Align to Path: which height of the type runs along the path. Each
/// character is measured by its own font, size and vertical scale, and in vertical type by its own
/// size and horizontal scale. An inline graphic moves as a character of its run would, by its
/// run's vertical scale in vertical type too. These distances are VectorCraft's own values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathAlign {
    /// The top of the font's em box: the type hangs below the path. The em box is the font's
    /// ideographic em box (from its `BASE` table, its typographic or `hhea` box, or its
    /// ideographs), else an em box centered on the cap height, else a box whose top is 0.88 em
    /// above the baseline. In vertical type the characters move half an em.
    Ascender,
    /// The bottom of the font's bounding box, else the font's descent: the type stands above the
    /// path. In vertical type the characters move half an em the other way.
    Descender,
    /// A line at half the height of the top of the font's H above the baseline, else at half its
    /// cap height, else at the middle of its em box. In vertical type the characters stay on the
    /// path.
    Center,
    /// The baseline (the default).
    #[default]
    Baseline,
}

impl PathAlign {
    pub const ALL: [PathAlign; 4] = [PathAlign::Ascender, PathAlign::Descender, PathAlign::Center, PathAlign::Baseline];
    pub fn id(self) -> &'static str {
        match self {
            PathAlign::Ascender => "ascender",
            PathAlign::Descender => "descender",
            PathAlign::Center => "center",
            PathAlign::Baseline => "baseline",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id().eq_ignore_ascii_case(s.trim()))
    }
}

/// Area Type Options: rows and columns, gutters, inset and first baseline of area type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AreaOptions {
    #[serde(deserialize_with = "de_rows_or_columns")]
    pub rows: usize,
    #[serde(deserialize_with = "de_rows_or_columns")]
    pub columns: usize,
    /// Gutter between rows/columns in points.
    pub gutter: f64,
    /// Gutter between rows in points when it differs from [`Self::gutter`], which is then the
    /// gutter between columns (left out when saved while unset).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_gutter: Option<f64>,
    /// Inset from the frame edges in points.
    pub inset: f64,
    pub first_baseline: FirstBaseline,
    /// How [`Self::first_baseline`] measures an Ascent and an Em Box Height. The font's metrics, the
    /// default, are left out when saved.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub first_baseline_measure: FirstBaselineMeasure,
    /// Minimum first-baseline offset in points.
    pub first_baseline_min: f64,
    /// Vertical alignment of the lines in each row/column.
    pub vertical_align: VerticalAlign,
    /// Where the `.ai` file this type came from sets its lines, when that isn't where
    /// [`Self::first_baseline`] and [`Self::vertical_align`] set them here. `None` for other type
    /// (left out when saved).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_shift: Option<LineShift>,
    /// Text Flow: by columns (the default, left out when saved) or by rows.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub flow: TextFlow,
    /// How the frame and its text fit each other (Auto Size, Shrink Text to Fit).
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub fit: AreaFit,
    /// Dynamic Text's Block ([`super::TextObject::dynamic_text`] on area type): the Desired word
    /// spacing the layout sets every paragraph with ([`super::TextObject::layout_justification`]), in
    /// percent of a word space (100, the default, is left out when saved).
    #[serde(skip_serializing_if = "AreaOptions::is_default_word_gap")]
    pub word_gap: f64,
    /// Dynamic Text's Block: the points added to each character's size to give its leading (0, the
    /// default, is left out when saved).
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub line_gap: f64,
}

impl Default for AreaOptions {
    fn default() -> Self {
        Self {
            rows: 1,
            columns: 1,
            gutter: 18.0,
            row_gutter: None,
            inset: 0.0,
            first_baseline: FirstBaseline::Ascent,
            first_baseline_measure: FirstBaselineMeasure::Font,
            first_baseline_min: 0.0,
            vertical_align: VerticalAlign::Top,
            line_shift: None,
            flow: TextFlow::Columns,
            fit: AreaFit::None,
            word_gap: Self::DEFAULT_WORD_GAP,
            line_gap: 0.0,
        }
    }
}

impl AreaOptions {
    /// The most rows, and the most columns, area type can have.
    pub const MAX_ROWS_COLUMNS: usize = 100;
    /// Block's word gap range (percent of a word space), the Justification word spacing range.
    pub const WORD_GAP: (f64, f64) = (0.0, 1000.0);
    /// Block's word gap new type starts with: the font's own word space.
    pub const DEFAULT_WORD_GAP: f64 = 100.0;
    /// Block's line gap range in points.
    pub const LINE_GAP: (f64, f64) = (-1296.0, 1296.0);
    /// The measure that [`Self::first_baseline`] uses: [`Self::first_baseline_measure`] for an Ascent
    /// and an Em Box Height, and the font's for the options that are the same with either.
    pub fn measure(&self) -> FirstBaselineMeasure {
        match self.first_baseline {
            FirstBaseline::Ascent | FirstBaseline::EmBoxHeight => self.first_baseline_measure,
            FirstBaseline::CapHeight | FirstBaseline::XHeight | FirstBaseline::Leading | FirstBaseline::Fixed => FirstBaselineMeasure::Font,
        }
    }
    /// Multiplies the lengths of the options by the scale of their type: the gutter between columns,
    /// which are apart along the lines, by `along`, and the one between rows and the first
    /// baseline's minimum by `between`. A frame of one cell keeps its unused gutters.
    ///
    /// The inset, one value for all four sides, takes `between`: an uneven scale has none for it.
    /// [`Self::line_gap`] is in document points already.
    pub(super) fn scale_lengths(&mut self, along: f64, between: f64) {
        let near = super::round_drawn_length;
        if self.rows > 1 || self.columns > 1 {
            let rows = near(self.row_gutter.unwrap_or(self.gutter) * between);
            self.gutter = near(self.gutter * along);
            self.row_gutter = (rows != self.gutter).then_some(rows);
        }
        self.inset = near(self.inset * between);
        self.first_baseline_min = near(self.first_baseline_min * between);
    }
    /// Multiplies by `k` the gutters that a frame of one cell doesn't use, which
    /// [`Self::scale_lengths`] keeps. The gutter that new area type has stays as it is.
    pub(super) fn scale_unused_gutters(&mut self, k: f64) {
        let new = Self::default();
        if self.rows > 1 || self.columns > 1 || (self.gutter, self.row_gutter) == (new.gutter, new.row_gutter) {
            return;
        }
        self.gutter = super::round_drawn_length(self.gutter * k);
        self.row_gutter = self.row_gutter.map(|rows| super::round_drawn_length(rows * k));
    }
    /// How much lower the first and the last line of each row/column are set than First Baseline and
    /// the vertical alignment say, as shares of the first line's ascent ([`LineShift`]): 0 for each
    /// once either option, or the measure of the first ([`Self::measure`]), is another than it was
    /// measured with. Top and Justify both hang the first line from the top, so the first line's share
    /// holds for both when it was measured with one. Only Justify has a share for the last line.
    /// [`super::TextObject::lines_lower`] gives the shares of type, vertical type included.
    pub(crate) fn lines_lower(&self) -> (f64, f64) {
        use VerticalAlign::{Justify, Top};
        let now = (self.first_baseline, self.measure());
        let Some(shift) = self.line_shift.filter(|s| (s.first_baseline, s.first_baseline_measure) == now) else { return (0.0, 0.0) };
        match (shift.vertical_align, self.vertical_align) {
            (Justify, Justify) => (shift.first, shift.last),
            (Top, Justify) | (Justify, Top) => (shift.first, 0.0),
            (measured, now) if measured == now => (shift.first, 0.0),
            _ => (0.0, 0.0),
        }
    }
    fn is_default_word_gap(v: &f64) -> bool {
        *v == Self::DEFAULT_WORD_GAP
    }
    /// Block's gaps kept within their ranges; a gap that is not a number gives its default.
    pub fn block_gaps(&self) -> (f64, f64) {
        let word = if self.word_gap.is_finite() { self.word_gap.clamp(Self::WORD_GAP.0, Self::WORD_GAP.1) } else { Self::DEFAULT_WORD_GAP };
        let line = if self.line_gap.is_finite() { self.line_gap.clamp(Self::LINE_GAP.0, Self::LINE_GAP.1) } else { 0.0 };
        (word, line)
    }
}

/// [`AreaOptions::rows`] or [`AreaOptions::columns`], read as a `u64` and clamped to
/// 1..=[`AreaOptions::MAX_ROWS_COLUMNS`].
fn de_rows_or_columns<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let n = usize::try_from(u64::deserialize(d)?).unwrap_or(usize::MAX);
    Ok(n.clamp(1, AreaOptions::MAX_ROWS_COLUMNS))
}

/// How area type and its frame fit each other. Serialized as `"none"`, `"autoHeight"` or
/// `{"shrinkText": {"minPercent": 50}}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AreaFit {
    /// The frame keeps its size; text that doesn't fit overflows.
    #[default]
    None,
    /// The frame's height follows the text (Illustrator's Auto Size): resolved by the engine after
    /// each edit, for rectangular frames of horizontal type in one row.
    AutoHeight,
    /// Text that overflows is scaled down (size, leading and baseline shift; not paragraph
    /// spacing) by the largest factor down to `min_percent` % that makes it fit, at layout time.
    ShrinkText {
        #[serde(rename = "minPercent", default = "AreaFit::default_min_percent")]
        min_percent: f64,
    },
}

impl AreaFit {
    /// The smallest Shrink Text to Fit percentage allowed.
    pub const MIN_PERCENT: f64 = 10.0;
    /// The Shrink Text to Fit percentage new settings start with.
    pub const DEFAULT_MIN_PERCENT: f64 = 50.0;
    fn default_min_percent() -> f64 {
        Self::DEFAULT_MIN_PERCENT
    }
    /// Its id: `none`, `autoHeight` or `shrinkText`.
    pub fn id(self) -> &'static str {
        match self {
            AreaFit::None => "none",
            AreaFit::AutoHeight => "autoHeight",
            AreaFit::ShrinkText { .. } => "shrinkText",
        }
    }
    /// The fit an id names (case, spaces, dashes and underscores ignored), with `min_percent`
    /// for Shrink Text (clamped to 10..100; a non-finite value gives the default).
    pub fn parse(id: &str, min_percent: Option<f64>) -> Option<Self> {
        match id.to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
            "none" | "off" => Some(AreaFit::None),
            "autoheight" | "autosize" => Some(AreaFit::AutoHeight),
            "shrinktext" | "shrinktexttofit" | "shrink" => {
                Some(AreaFit::ShrinkText { min_percent: Self::clamp_percent(min_percent.unwrap_or(Self::DEFAULT_MIN_PERCENT)) })
            }
            _ => None,
        }
    }
    /// A Shrink Text minimum percentage within 10..100 (the default when not finite).
    pub fn clamp_percent(p: f64) -> f64 {
        if p.is_finite() { p.clamp(Self::MIN_PERCENT, 100.0) } else { Self::DEFAULT_MIN_PERCENT }
    }
    /// Shrink Text's minimum scale factor (0.1..1), if this is Shrink Text.
    pub fn min_scale(self) -> Option<f64> {
        match self {
            AreaFit::ShrinkText { min_percent } => Some(Self::clamp_percent(min_percent) / 100.0),
            _ => None,
        }
    }
}
