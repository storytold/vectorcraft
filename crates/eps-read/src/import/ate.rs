//! The text of an Illustrator editing copy.
//!
//! The editing copy of a file keeps the characters of its text objects, with their fonts, sizes,
//! colours and where they sit, in one text document of its own: between `%AI11_BeginTextDocument`
//! and `%AI11_EndTextDocument`, ASCII85 of nested dictionaries with numbers for keys (names in files
//! saved for version 11, and for keys newer than the version a file is saved for: see [`names`]).
//! A text object in a layer is only a stub naming its story in it (`/StoryIndex`).
//!
//! The format isn't documented. Most of what is read here was worked out from the files of the
//! project's users, used locally and never committed, by comparing it with the type their pages
//! draw: the meaning of those keys was checked against the page's own type in more than a thousand
//! text objects, and it is only used for the keys that matched. The Type on a Path Options of key
//! 11 of a frame come from test files saved with one option changed at a time, used locally and
//! never committed. Point type, area type and type on a path are read; a story in a frame of any
//! other kind is left alone: it has no text, and the importer says so.
//!
//! Where type sits: a story lays its lines out round a point `F` (the anchor: the start of a line of
//! left-aligned type, the middle of a centred one, the end of a right-aligned one), each line with an
//! offset from it. A right-to-left paragraph (key `33` of its attributes) swaps the two: its
//! "left"-aligned lines end at the anchor and its "right"-aligned ones start there. The frame of the
//! story gives a matrix that carries that layout onto the canvas of the app, which is 16383 points a
//! side, with its centre at 8191.5. The `/RulerOrigin` entry after the text document's characters is the
//! canvas point of the art's origin; a file without one has the canvas's centre at the centre of its
//! `%AI3_TemplateBox` ([`type_center`]). A story without a layout has its point type's anchor at its
//! frame's point. See [`Story::place`].

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_eps::ai_lex::{Lexer, Tok};
use craft_geom::path::measured_arclen;
use craft_geom::{Affine, PathData, Point, Rect};
use kurbo::{BezPath, CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathEl, PathSeg, QuadBez};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{MAX_AKI, round_drawn_length};
use vectorcraft_doc::{
    Burasagari, CharPosition, CharStyle, Composer, DocSetup, HyphenationOptions, JustificationOptions, Justify, Kinsoku, KinsokuShoriType, LineCap,
    LineJoin, Mojikumi, Node, NodeId, NodeKind, OpticalSpacing, ParaDirection, ParaStyle, PathAlign, PathEffect, ShownText, SingleWordJustify,
    TabAlign, TabStop, TextKind, TextObject, TextRun, TextStyleDef,
};

use super::ai::{MAX_AI_ART_COORD, PaintRoom, TypePaint};
use crate::ai_editing::LINE_SHIFT;

pub mod mojikumi;
mod names;
mod open_type;
mod page_size;

pub use open_type::{OpenType, held_features};
pub use page_size::{holds_sized_type, recover_ai_page_sizes};

/// Unique sheet names. The first sheet is the built-in Normal.
fn style_names(sheets: &[Val], normal: &str) -> Vec<Option<String>> {
    let names: Vec<Option<String>> = sheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| {
            if index == 0 {
                Some(normal.to_string())
            } else {
                sheet.get("0").and_then(Val::str).filter(|name| !name.is_empty() && name.len() <= MAX_STYLE_NAME_BYTES).map(str::to_string)
            }
        })
        .collect();
    let mut counts = HashMap::<String, usize>::new();
    for name in names.iter().skip(1).flatten().filter(|name| name.as_str() != normal) {
        *counts.entry(name.clone()).or_default() += 1;
    }
    names
        .into_iter()
        .enumerate()
        .map(|(index, name)| if index == 0 { Some(normal.to_string()) } else { name.filter(|name| name != normal && counts.get(name) == Some(&1)) })
        .collect()
}

/// Longest story read (bytes).
pub const MAX_STORY: usize = 1 << 20;
/// Biggest text document read (bytes, decoded).
pub const MAX_BYTES: usize = 64 << 20;
/// Deepest nesting read.
const MAX_DEPTH: usize = 64;
/// Most values read.
pub const MAX_VALUES: usize = 4_000_000;
/// The centre of the app's canvas, in the units of its text document.
pub(super) const CANVAS_CENTRE: f64 = 8191.5;

/// A value of the text document.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Val {
    Num(f64),
    Str(String),
    Name(String),
    Bool(bool),
    List(Vec<Val>),
    Dict(BTreeMap<String, Val>),
}

impl Val {
    fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Dict(d) => d.get(key),
            _ => None,
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Val> {
        match self {
            Val::Dict(d) => d.get_mut(key),
            _ => None,
        }
    }

    /// Removes the entry `key` of a dictionary and returns it, without copying it.
    fn take(&mut self, key: &str) -> Option<Val> {
        match self {
            Val::Dict(d) => d.remove(key),
            _ => None,
        }
    }

    fn num(&self) -> Option<f64> {
        #[cfg(test)]
        NUMBERS_READ.set(NUMBERS_READ.get() + 1);
        match self {
            Val::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    fn flag(&self) -> Option<bool> {
        match self {
            Val::Bool(on) => Some(*on),
            _ => None,
        }
    }

    fn str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    fn list(&self) -> &[Val] {
        match self {
            Val::List(l) => l,
            _ => &[],
        }
    }

    /// [`Self::list`] as an owned vector, without copying the items: empty when this isn't a list.
    fn into_list(self) -> Vec<Val> {
        match self {
            Val::List(l) => l,
            _ => Vec::new(),
        }
    }

    fn nums(&self) -> Option<Vec<f64>> {
        self.list().iter().map(Val::num).collect()
    }

    /// Read the items of [`Val::list`], which is empty for a non-list value. Check for exactly `N`
    /// items before reading any, and require each item read to be a finite number.
    fn nums_exact<const N: usize>(&self) -> Option<[f64; N]> {
        (self.list().len() == N).then(|| self.nums()).flatten()?.try_into().ok()
    }

    /// Read up to the first `max` items of [`Val::list`], which is empty for a non-list value.
    /// Each item read must be a finite number. Later items are ignored.
    fn first_nums(&self, max: usize) -> Option<Vec<f64>> {
        self.list().iter().take(max).map(Val::num).collect()
    }

    /// The first `N` items of [`Val::list`], each a finite number: `None` when it has fewer. Later
    /// items are ignored.
    fn leading_nums<const N: usize>(&self) -> Option<[f64; N]> {
        self.first_nums(N)?.try_into().ok()
    }

    /// The `name` entry of a dictionary that is a typed node (`/99 /name`).
    fn is_node(&self, name: &str) -> bool {
        matches!(self.get("99"), Some(Val::Name(n)) if n == name)
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    budget: usize,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        while self.b.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Option<Val> {
        self.skip_space();
        self.budget = self.budget.checked_sub(1)?;
        let c = *self.b.get(self.at)?;
        match c {
            b'<' if self.b.get(self.at + 1) == Some(&b'<') => {
                if depth > MAX_DEPTH {
                    return None;
                }
                self.at += 2;
                let mut d = BTreeMap::new();
                loop {
                    self.skip_space();
                    if self.b.get(self.at..self.at + 2) == Some(b">>") {
                        self.at += 2;
                        return Some(Val::Dict(d));
                    }
                    let key = self.key()?;
                    let v = self.value(depth + 1)?;
                    d.insert(key, v);
                }
            }
            b'[' => {
                if depth > MAX_DEPTH {
                    return None;
                }
                self.at += 1;
                let mut l = vec![];
                loop {
                    self.skip_space();
                    if self.b.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Some(Val::List(l));
                    }
                    l.push(self.value(depth + 1)?);
                }
            }
            b'(' => self.string(),
            b'/' => Some(Val::Name(self.key()?)),
            _ => {
                let start = self.at;
                while self.b.get(self.at).is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'/')) {
                    self.at += 1;
                }
                let word = std::str::from_utf8(self.b.get(start..self.at)?).ok()?;
                match word {
                    "true" => Some(Val::Bool(true)),
                    "false" => Some(Val::Bool(false)),
                    "" => None,
                    w => Some(Val::Num(w.parse().ok()?)),
                }
            }
        }
    }

    /// A `/name`, without its slash.
    fn key(&mut self) -> Option<String> {
        self.skip_space();
        if self.b.get(self.at) != Some(&b'/') {
            return None;
        }
        self.at += 1;
        let start = self.at;
        while self.b.get(self.at).is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'/')) {
            self.at += 1;
        }
        Some(String::from_utf8_lossy(self.b.get(start..self.at)?).into_owned())
    }

    /// A string: up to the first `)` that isn't escaped; UTF-16 when it starts with a byte order mark.
    fn string(&mut self) -> Option<Val> {
        self.at += 1;
        let mut bytes = vec![];
        loop {
            let c = *self.b.get(self.at)?;
            self.at += 1;
            match c {
                b')' => break,
                b'\\' => {
                    let e = *self.b.get(self.at)?;
                    self.at += 1;
                    bytes.push(match e {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'b' => 8,
                        b'f' => 12,
                        b'0'..=b'7' => {
                            let mut v = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.b.get(self.at) {
                                    Some(d @ b'0'..=b'7') => {
                                        v = v * 8 + u32::from(d - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            (v & 0xff) as u8
                        }
                        other => other,
                    });
                }
                c => bytes.push(c),
            }
            if bytes.len() > MAX_BYTES {
                return None;
            }
        }
        Some(Val::Str(match bytes.strip_prefix(&[0xfe, 0xff]) {
            Some(rest) => {
                let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|p| u16::from_be_bytes(*p)).collect();
                String::from_utf16_lossy(&units)
            }
            None => bytes.iter().map(|b| char::from(*b)).collect(),
        }))
    }
}

/// The values of a text document: its top-level `/key value` pairs.
fn read(bytes: &[u8]) -> Option<Val> {
    let mut r = Reader { b: bytes, at: 0, budget: MAX_VALUES };
    let mut d = BTreeMap::new();
    loop {
        r.skip_space();
        if r.at >= bytes.len() {
            return Some(Val::Dict(d));
        }
        let key = r.key()?;
        let v = r.value(0)?;
        d.insert(key, v);
    }
}

/// Most character styles read of a text document, and most styles a run's style is followed
/// through to the ones they are based on.
pub const MAX_SHEETS: usize = 4096;
const MAX_SHEETS_BASED_ON: usize = 16;
/// Longest name read of a character or paragraph style.
pub const MAX_STYLE_NAME_BYTES: usize = 256;
/// The catalog stores tabs as JSON objects, unlike the story's compact tab vectors.
pub const MAX_PARA_STYLE_TABS: usize = 1 << 16;
/// The name of the character style every other one is based on.
pub const NORMAL_CHAR_STYLE: &str = "[Normal Character Style]";
/// The name of the paragraph style every other one is based on.
pub const NORMAL_PARA_STYLE: &str = "[Normal Paragraph Style]";

/// Most runs of manual kerning read of one story; the characters past them keep their style's
/// kerning.
pub const MAX_KERN_RUNS: usize = 1 << 16;

/// Most frames read of one story.
pub const MAX_FRAMES: usize = 4096;
/// Most path segments read of a frame.
pub const MAX_SEGMENTS: usize = 1 << 16;

/// The kind of a frame by what it carries: [`POINT_FRAME`], 1 for area type, 2 for type on a path.
fn frame_kind(carries: &Val) -> i64 {
    carries.get("0").and_then(Val::num).unwrap_or(0.0) as i64
}

/// [`frame_kind`] of point type, which has no path.
const POINT_FRAME: i64 = 0;

/// Where a frame puts its story's text.
#[derive(Debug, Clone, PartialEq)]
enum FrameKind {
    /// Point type: the matrix carries the layout (its anchor at the origin of its lines) onto the
    /// canvas.
    Point([f64; 6]),
    /// Area type flowed inside a path: its cubic segments on the canvas, four points each, the Area
    /// Type Options the frame keeps, and the frame's matrix (the segments are already on the
    /// canvas; the matrix turns and scales the lines inside them).
    Area(Vec<[f64; 8]>, AreaFrame, [f64; 6]),
    /// Type on a path, from `start` to `end` (segment index and the place in that segment), its
    /// segments on the canvas, and the frame's matrix.
    OnPath { segments: Vec<[f64; 8]>, start: f64, end: f64, options: PathFrame, matrix: [f64; 6] },
}

/// The matrix of a frame that keeps none: its frame and layout are already on the canvas.
const NO_MATRIX: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Segment `s` (four points) carried onto the canvas by the frame matrix `m`.
fn on_canvas(m: &[f64; 6], s: &[f64; 8]) -> [f64; 8] {
    let [a, b, c, d, e, f] = *m;
    let mut out = *s;
    for [x, y] in out.as_chunks_mut::<2>().0 {
        (*x, *y) = (a * *x + c * *y + e, b * *x + d * *y + f);
    }
    out
}

/// The scale of the frame matrix `m` and its turn (the matrix without its scale or its move, with
/// the mirror of one that mirrors), or `None` for a matrix that has no size, isn't finite or can't be
/// turned back.
fn turn_of(m: &[f64; 6]) -> Option<(f64, Affine)> {
    let [a, b, c, d, ..] = *m;
    let scale = (a * d - b * c).abs().sqrt();
    let turn = Affine::new([a / scale, b / scale, c / scale, d / scale, 0.0, 0.0]);
    // The norm says how far the type reaches off its path ([`Story::region`]).
    let usable = turn.spectral_norm().is_finite() && turn.inverse().is_finite();
    (scale.is_finite() && scale > 1e-6 && usable).then_some((scale, turn))
}

/// How far from a turn and one scale the matrix of a path frame may be, as a share of that scale,
/// for its type to be made without the stretch: its glyphs are then off by at most about a
/// thousandth of their size.
const EVEN_PATH_TYPE: f64 = 1e-3;

/// The scale of the frame `kind` and the transform its text object takes round it
/// ([`Story::node`]; `threaded`: a frame past the first of threaded type), or `None` when no text
/// object is made from it: a point frame of threaded type, or a frame matrix [`turn_of`] refuses.
/// Rainbow type's glyphs on a path follow its tangent and grow by one scale, so it takes no
/// transform from a matrix that only turns and scales it (within [`EVEN_PATH_TYPE`]). A matrix that
/// also stretches, slants or mirrors the type, or turns type of another effect, is its transform,
/// with the path in the type's own space.
fn frame_turn(kind: &FrameKind, threaded: bool) -> Option<(f64, Affine)> {
    match kind {
        FrameKind::Point(m) => turn_of(m).filter(|_| !threaded),
        FrameKind::Area(_, _, m) => turn_of(m),
        FrameKind::OnPath { matrix, options, .. } => turn_of(matrix).map(|(scale, turn)| {
            let [a, b, c, d, ..] = turn.as_coeffs();
            // Only Rainbow lays its glyphs out the same however the path is turned: the other
            // effects keep an axis of the type's own space, and Gravity its path's box.
            let even = options.effect == PathEffect::Rainbow && (a - d).abs() < EVEN_PATH_TYPE && (b + c).abs() < EVEN_PATH_TYPE;
            (scale, if even { Affine::IDENTITY } else { turn })
        }),
    }
}

/// The Type on a Path Options a frame of type on a path keeps at key 11. Each stays at its default
/// where the frame leaves the key out or keeps a value that can't be read. A frame with key 6 true
/// keeps its defaults: what that state stores for these options isn't known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct PathFrame {
    /// Key 1: 1 Skew, 2 3D Ribbon, 3 Stair Step, 4 Gravity. Rainbow is the key left out.
    effect: PathEffect,
    /// Key 2: 0 Ascender, 1 Descender, 2 Center. Baseline is the key left out.
    align: PathAlign,
    /// Key 0: the type is flipped across its path. The frame's path runs as it did before the flip,
    /// from the start of its range.
    flip: bool,
    /// Key 4, or key 18 where key 4 is left out (files that keep both keep the same number there),
    /// in the text document's units, held to ±[`MAX_SPACING_NUMBER`]; 0 where the frame leaves both out.
    /// It is the height over the path, towards the glyphs' tops, that the file spaces type on a path
    /// round curves by ([`spacing_share`]). In the files read so far it is a whole number that is
    /// mostly the far edge of the line: its ascent at baseline alignment (its layout's key 14,
    /// rounded), and below 0 its descent at ascender alignment, though not always (a line set larger
    /// since keeps its number). Whether it is Type on a Path Options › Spacing isn't known.
    spacing: f64,
}

/// The largest spacing number a frame's options keep ([`PathFrame::spacing`]), either side of 0.
pub const MAX_SPACING_NUMBER: f64 = 1000.0;

/// The share of a frame's spacing number ([`PathFrame::spacing`]) that spaces its type
/// (`TextObject::path_spacing`): a fifth where it closes the glyphs up, and half where it opens them
/// up. It `closes` them where the number and the path's turn have the same sign: a height over the
/// path where the path turns away from the glyphs' tops, or one below it where the path turns towards
/// them. Measured from where files put the glyphs of Rainbow type, either way the path turns: with a
/// number above 0 aligned by the baseline, and below 0 aligned by the ascender (one file so far where
/// such a number opens them up). On a path that bends both ways, each stretch takes its own share.
/// That a number below 0 does the same at the baseline is inferred.
pub fn spacing_share(closes: bool) -> f64 {
    if closes { 0.2 } else { 0.5 }
}

impl PathFrame {
    /// The options frame data `carries` keeps.
    fn read(carries: &Val) -> PathFrame {
        let Some(options) = carries.get("11") else { return PathFrame::default() };
        if matches!(options.get("6"), Some(Val::Bool(true))) {
            return PathFrame::default();
        }
        let code = |k: &str| options.get(k).and_then(Val::num);
        let effect = match code("1") {
            Some(1.0) => PathEffect::Skew,
            Some(2.0) => PathEffect::Ribbon3d,
            Some(3.0) => PathEffect::StairStep,
            Some(4.0) => PathEffect::Gravity,
            _ => PathEffect::Rainbow,
        };
        let align = match code("2") {
            Some(0.0) => PathAlign::Ascender,
            Some(1.0) => PathAlign::Descender,
            Some(2.0) => PathAlign::Center,
            _ => PathAlign::Baseline,
        };
        // Held as a spacing fitted from the layout is (`path_spacing`).
        let spacing = code("4").or_else(|| code("18")).filter(|v| v.is_finite()).map_or(0.0, |v| v.clamp(-MAX_SPACING_NUMBER, MAX_SPACING_NUMBER));
        PathFrame { effect, align, flip: matches!(options.get("0"), Some(Val::Bool(true))), spacing }
    }
}

/// The Area Type Options an area frame keeps, in the units of the text document: each `None`
/// where the frame leaves the key out or keeps a value that can't be read, so the option stays as
/// it was.
#[derive(Debug, Clone, Default, PartialEq)]
struct AreaFrame {
    /// Key 3, the rows.
    rows: Option<usize>,
    /// Key 4, the columns.
    columns: Option<usize>,
    /// Key 7, the gutter between rows.
    row_gutter: Option<f64>,
    /// Key 8, the gutter between columns.
    column_gutter: Option<f64>,
    /// Key 9, the inset from the frame's edges, which a frame without one leaves out.
    inset: Option<f64>,
    /// Key 10, the first baseline (`0` its kind, `1` its minimum). Without it the first baseline
    /// is Ascent.
    first_baseline: Option<(vectorcraft_doc::FirstBaseline, f64)>,
    /// Key 13, the vertical alignment, in the order of [`vectorcraft_doc::VerticalAlign::ALL`]: 0
    /// top, as without the key, 1 center, 2 bottom, 3 justify. Files with 1 have their lines in the
    /// middle of the frame. 2 and 3 follow the order of the options, and no file with them has been
    /// compared.
    vertical_align: Option<vectorcraft_doc::VerticalAlign>,
    /// The line shift that a [`LINE_SHIFT`] comment gives the frame, which only VectorCraft's data has:
    /// [`Texts::read`] puts it under that name, as JSON.
    line_shift: Option<vectorcraft_doc::LineShift>,
}

/// Longest gutter, inset or first-baseline minimum, as `text.areaOptions` caps them: read in the
/// units of the text document, and again in document points once scaled.
pub const MAX_AREA_LENGTH: f64 = 10_000.0;

/// Whether an area length fits the document at its current scale.
pub(super) fn area_length_fits(length: f64) -> bool {
    length <= MAX_AREA_LENGTH
}

impl AreaFrame {
    /// The options frame data `carries` keeps.
    fn read(carries: &Val) -> AreaFrame {
        // A whole number, at most `max`.
        let whole = |v: &Val, max: f64| v.num().filter(|n| n.fract() == 0.0 && *n >= 0.0).map(|n| n.min(max) as usize);
        let max = vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS;
        let count = |k: &str| carries.get(k).and_then(|v| whole(v, max as f64)).filter(|n| *n >= 1);
        let length = |v: Option<&Val>| v.and_then(Val::num).filter(|n| *n >= 0.0).map(|n| n.min(MAX_AREA_LENGTH));
        let first_baseline = carries.get("10").and_then(|b| {
            use vectorcraft_doc::FirstBaseline as F;
            let kind = match whole(b.get("0")?, 99.0)? {
                0 => F::Fixed,
                2 => F::CapHeight,
                3 => F::Leading,
                4 => F::XHeight,
                5 => F::EmBoxHeight,
                // Legacy (6) has no first baseline of its own here: the first baseline stays as it
                // was.
                _ => return None,
            };
            Some((kind, length(b.get("1")).unwrap_or(0.0)))
        });
        AreaFrame {
            rows: count("3"),
            columns: count("4"),
            row_gutter: length(carries.get("7")),
            column_gutter: length(carries.get("8")),
            inset: length(carries.get("9")),
            first_baseline,
            vertical_align: carries.get("13").and_then(|v| vectorcraft_doc::VerticalAlign::ALL.get(whole(v, 99.0)?).copied()),
            line_shift: carries.get(LINE_SHIFT).and_then(|json| serde_json::from_str(json.str()?).ok()),
        }
    }

    /// Sets the options it keeps on `area`, its lengths at `scale` (document points to a unit).
    fn apply(&self, area: &mut vectorcraft_doc::AreaOptions, scale: f64) {
        if let Some(n) = self.rows {
            area.rows = n;
        }
        if let Some(n) = self.columns {
            area.columns = n;
        }
        // A gutter the frame leaves out stays as it was.
        let (row, column) = (area.row_gutter.unwrap_or(area.gutter), area.gutter);
        let scaled = |g: f64| (g * scale).min(MAX_AREA_LENGTH);
        let row = self.row_gutter.map_or(row, scaled);
        area.gutter = self.column_gutter.map_or(column, scaled);
        area.row_gutter = (row != area.gutter).then_some(row);
        area.inset = self.inset.map_or(area.inset, scaled);
        if let Some((kind, min)) = self.first_baseline {
            area.first_baseline = kind;
            area.first_baseline_min = scaled(min);
        }
        area.vertical_align = self.vertical_align.unwrap_or(area.vertical_align);
        area.line_shift = self.line_shift;
    }
}

/// A paragraph's attributes, as the text document keeps them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Para {
    style_name: Option<String>,
    justify: u8,
    /// A right-to-left paragraph: its left and right alignments are each other's (the line of
    /// "left"-aligned type ends at its anchor).
    rtl: bool,
    first_indent: f64,
    left_indent: f64,
    right_indent: f64,
    space_before: f64,
    space_after: f64,
    hyphenate: bool,
    /// Key 7: the share of its type size a line takes as its auto leading (1.2: 120%, the default;
    /// Justification… sets 0 to 500%:
    /// https://helpx.adobe.com/illustrator/using/line-character-spacing.html). `None`: the default.
    auto_leading: Option<f64>,
    /// Keys 10 to 15, in the order of Paragraph panel menu › Hyphenation…: Words Longer Than,
    /// After First, Before Last, Hyphen Limit, Hyphenation Zone (pt) and Hyphenate Capitalized
    /// Words. A value that can't be read, or is out of its range, keeps the default.
    hyphenation: HyphenationOptions,
    /// Keys 17, 18 and 19, in the order of Paragraph panel menu › Justification…: Word Spacing,
    /// Letter Spacing and Glyph Scaling, each `[min, desired, max]` as a share (1.0 is 100%).
    /// `None` where the paragraph leaves the key out or keeps a value that can't be read.
    spacing: [Option<[f64; 3]>; 3],
    /// Key 20: Single Word Justification, in the numbers of `justify`: 0 left, 1 right, 2 center, 6
    /// Full Justify. `None`: the default, where no level has a value that can be read.
    single_word: Option<u8>,
    /// Key 30, its list (key 0): the tab stops, each its position from the frame's left edge (key
    /// 0), alignment (key 1: 0 left, the default, 1 center, 2 right, 3 decimal, in the order of
    /// the Tabs panel's buttons), leader (key 2, as [`held_leader`] gives it) and the character a
    /// decimal stop aligns on (key 3, a period without one), sorted. A stop that can't be read is
    /// left out, and so are those past the first [`MAX_TABS`].
    tabs: Vec<TabStop>,
    /// The paragraph has more than [`MAX_TABS`] stops, or a leader of more than
    /// [`TabStop::MAX_LEADER`] characters: those past them were left out.
    tabs_truncated: bool,
    /// Key 27: the Kinsoku set, `/nil` for None, else the index of one of the document's sets
    /// ([`Texts::kinsoku_sets`]). `None`: the default.
    kinsoku: Option<Kinsoku>,
    /// Key 27 names a set of the document that isn't Hard or Soft: the paragraph takes the set it
    /// would have without it.
    kinsoku_custom: bool,
    /// Key 25: Kinsoku Shori Type, 0 Push In First, 1 Push Out First, 2 Push Out Only. `None`: the
    /// default.
    kinsoku_type: Option<KinsokuShoriType>,
    /// Key 24: Burasagari, 0 None, 1 Regular, 2 Force. `None`: the default.
    burasagari: Option<Burasagari>,
    /// Key 23: Bunri-Kinshi.
    bunri_kinshi: bool,
    /// Key 21: Roman Hanging Punctuation.
    roman_hanging: bool,
    /// Key 26: Kurikaeshi Moji Shori.
    kurikaeshi: bool,
    /// Key 29: the Every-line Composer when true, the Single-line Composer when false. `None`: the
    /// default.
    every_line: Option<bool>,
    /// Key 28: the Mojikumi set, `/nil` for None, else the index of one of the document's sets
    /// ([`Texts::mojikumi_sets`]). `None`: the default.
    mojikumi: Option<Mojikumi>,
    /// Key 28 names a set of the document that VectorCraft doesn't have: the paragraph takes the
    /// set it would have without it.
    mojikumi_custom: bool,
}

/// The name of the document's predefined Hard Kinsoku set (key 0 of its entry in the document's
/// Kinsoku sets).
const KINSOKU_HARD: &str = "PhotoshopKinsokuHard";
/// The name of the document's predefined Soft Kinsoku set.
const KINSOKU_SOFT: &str = "PhotoshopKinsokuSoft";
/// The warning when a paragraph's Kinsoku set is one VectorCraft doesn't have.
pub(crate) const KINSOKU_SETS_LEFT_OUT: &str = "custom Kinsoku sets were left out: their paragraphs take the set their paragraph style has";
/// The warning when a paragraph's Mojikumi set is one VectorCraft doesn't have.
pub(crate) const MOJIKUMI_SETS_LEFT_OUT: &str =
    "Mojikumi sets VectorCraft doesn't have were left out: their paragraphs take the set their paragraph style has";

/// The sets at key `key` of the resources of text document `doc` (the list at its key 0), in
/// order, each by its name (key 0 of the set) as `by_name` knows it, `None` for a set it doesn't
/// know.
fn named_sets<T>(doc: &Val, key: &str, by_name: impl Fn(&str) -> Option<T>) -> Vec<Option<T>> {
    let list = doc.get("0").and_then(|d| d.get(key)).and_then(|s| s.get("0")).map(Val::list).unwrap_or_default();
    list.iter().map(|s| s.get("0").and_then(|r| r.get("0")).and_then(Val::str).and_then(&by_name)).collect()
}

/// The Kinsoku sets of text document `doc` (key 4 of its resources): Hard or Soft, by the
/// predefined sets' names or the shorter names newer files give them, `None` for any other set.
fn kinsoku_sets(doc: &Val) -> Vec<Option<Kinsoku>> {
    named_sets(doc, "4", |name| match name {
        KINSOKU_HARD | "Hard" => Some(Kinsoku::Hard),
        KINSOKU_SOFT | "Soft" => Some(Kinsoku::Soft),
        _ => None,
    })
}

/// The Mojikumi sets of text document `doc` (key 3 of its resources): the predefined sets
/// VectorCraft has, by name, `None` for any other set.
fn mojikumi_sets(doc: &Val) -> Vec<Option<Mojikumi>> {
    named_sets(doc, "3", |name| match name {
        "YakumonoHankaku" => Some(Mojikumi::YakumonoHankaku),
        "GyomatsuYakumonoHankaku" => Some(Mojikumi::GyomatsuYakumonoHankaku),
        "GyomatsuYakumonoZenkaku" => Some(Mojikumi::GyomatsuYakumonoZenkaku),
        "YakumonoZenkaku" => Some(Mojikumi::YakumonoZenkaku),
        "GyomatsuYakumonoZenkakuOrHankaku" => Some(Mojikumi::GyomatsuYakumonoZenkakuOrHankaku),
        "TsumeGumi" => Some(Mojikumi::TsumeGumi),
        "BetaGumi" => Some(Mojikumi::BetaGumi),
        _ => None,
    })
}

/// Most tab stops read for one paragraph.
pub const MAX_TABS: usize = 1024;
/// Largest tab stop position read (in the text document's units), as `text.tabs.set` takes it.
pub const MAX_TAB_POSITION: f64 = 100_000.0;
/// Most tab stops a story's paragraphs take in all: a paragraph style's stops are copied into
/// every paragraph that has them. The paragraphs past it take the default stops, with a warning.
pub const MAX_STORY_TABS: usize = 1 << 20;
/// The warning when [`MAX_TABS`] or [`MAX_STORY_TABS`] leaves tab stops out, or [`held_leader`] the
/// end of a leader. The text matches the warning in `ai/legacy_text.rs`.
pub(crate) const TABS_LEFT_OUT: &str = "tab stops past VectorCraft's limits were left out";
/// The warning when [`MAX_PARA_STYLE_TABS`] leaves paragraph styles out.
pub(crate) const PARA_STYLES_LEFT_OUT: &str =
    "paragraph styles with tab stops past VectorCraft's limits were left out: text in them keeps its settings, without the style";

/// The tab leader `text` as a stop read here has it: its first [`TabStop::MAX_LEADER`] characters,
/// without control characters.
pub fn held_leader(text: &str) -> String {
    text.chars().take(TabStop::MAX_LEADER).filter(|c| !c.is_control()).collect()
}

/// Is `c` white space that an underline or a strikethrough shows on: a space or a tab, not the end of a
/// line or paragraph?
pub fn takes_line(c: char) -> bool {
    c.is_whitespace() && (c == '\t' || !c.is_control()) && !matches!(c, '\u{2028}' | '\u{2029}')
}

/// The text of one story, in the units of the text document.
#[derive(Clone, Debug)]
pub(super) struct Story {
    /// The characters, with `\r` ending paragraphs and `\x03` ending lines.
    text: String,
    /// The anchor of the first frame's layout.
    anchor: (f64, f64),
    /// Where each of the first frame's lines starts, from the anchor.
    lines: Vec<(f64, f64)>,
    /// Where the first frame's lines end ([`laid_out_lines`]).
    laid_out: Vec<(usize, bool)>,
    /// How the first frame's lines set the story's characters beside each other; `None` when they
    /// don't hold all of it ([`glyph_spacing`]).
    spacing: Option<GlyphSpacing>,
    /// The frames the story flows through, in order.
    frames: Vec<FrameKind>,
    /// `(characters, paragraph)` in order.
    paras: Vec<(usize, Para)>,
    /// `(characters, style)` in order.
    runs: Vec<(usize, Style)>,
    /// `(characters, manual kerning)` in order: thousandths of an em after each of those characters
    /// (key 8 of the story's text, a run's value its key 0), `None` where the style's own kerning
    /// ([`Style::auto_kerning`]) applies. Empty when the story has none.
    kerns: Vec<(usize, Option<f64>)>,
    /// Type on a path: the spacing its first frame's layout implies ([`path_spacing`]); `None` where
    /// the layout keeps no glyph positions to measure it from ([`Story::space_on_path`] gives it
    /// then).
    path_spacing: Option<f64>,
    /// Vertical type (Type › Type Orientation › Vertical): its lines are columns, from right to
    /// left. Its layout's lines run down from the anchor, each column further left.
    vertical: bool,
    /// Tab stops past [`MAX_STORY_TABS`] were left out of its paragraphs.
    tabs_left_out: std::cell::Cell<bool>,
}

/// Spend `budget` on the tab stops `tabs`: when there aren't enough left, they're left out and freed
/// (the default stops apply). Whether they were.
fn spend_tabs(tabs: &mut Vec<TabStop>, budget: &mut usize) -> bool {
    if tabs.len() <= *budget {
        *budget -= tabs.len();
        false
    } else {
        *tabs = Vec::new();
        true
    }
}

#[derive(Clone, Debug)]
struct Style {
    style_name: Option<String>,
    /// The font its record names, as the fonts the app has set it ([`DocFont::font`]).
    font: Option<Font>,
    /// The record's name is longer than is read ([`DocFont::cut`]).
    font_name_cut: bool,
    size: f64,
    /// `None`: auto.
    leading: Option<f64>,
    tracking: f64,
    baseline_shift: f64,
    /// Key 10, Character Rotation in degrees, counter-clockwise as [`CharStyle::rotation`].
    rotation: f64,
    /// Key 11, the automatic kerning of characters without a manual value.
    auto_kerning: AutoKerning,
    h_scale: f64,
    v_scale: f64,
    fill: Option<Color>,
    overprint_fill: bool,
    stroke: Option<Color>,
    /// The paint of the fill or the stroke in place of its colour: the one the art style named by
    /// key 5 of its paint gives ([`Texts::with_paints`]), a pattern or gradient placed in art space
    /// or a colour linked to its swatch. `None` for any other paint, which keeps its colour.
    fill_paint: Option<Arc<TypePaint>>,
    stroke_paint: Option<Arc<TypePaint>>,
    /// Key 63, the stroke's weight. Type without a stroke has one where its own attributes or those
    /// of a style other than `[Normal Character Style]` give it one, and else 0.
    stroke_width: f64,
    /// Key 61, the stroke's cap: 0 butt, 1 round, 2 projecting (square).
    stroke_cap: LineCap,
    /// Key 62, the stroke's join: 0 miter, 1 round, 2 bevel.
    stroke_join: LineJoin,
    /// Key 64, the stroke's miter limit (a multiple of the stroke weight).
    stroke_miter_limit: f64,
    /// Key 60 true: the stroke overprints (Overprint Stroke).
    overprint_stroke: bool,
    /// Key 12, the case: 1 Small Caps, 2 All Caps.
    caps: u8,
    /// The size of Small Caps, in percent of the font size: the document's ([`Scripts`]).
    small_caps_size: f64,
    /// Key 13, the position: 1 Superscript, 2 Subscript, each at the document's proportions
    /// ([`Scripts`]). Any other value, or no key in the run, its character style or the defaults,
    /// is Normal.
    position: CharPosition,
    /// Key 35 at 3: Tate-chu-yoko, the characters set across the column as one block.
    tate_chu_yoko: bool,
    /// Key 35 at 1 (Standard): Standard Vertical Roman Alignment, half-width characters upright in
    /// a column. Any other value, or no key in the run, its character style or the defaults, is off.
    standard_vertical_roman: bool,
    /// The dictionary language of the run, as a BCP 47 tag.
    language: Option<&'static str>,
    /// Keys 49 and 50, Insert Aki Left and Right ([`CharStyle::aki_left`]), in 1/1000 em.
    aki_left: f64,
    aki_right: f64,
    /// Key 16 at 1 or 2: Underline.
    underline: bool,
    /// Key 15 at 1 or 2: Strikethrough.
    strikethrough: bool,
    /// The OpenType settings, by their keys in [`open_type`].
    open_type: OpenType,
}

/// Dictionary languages in a text document's character features. Earlier EPS text uses a
/// different numbering for the `XL` operator. Spelling reform variants use the same language
/// tag when VectorCraft has one dictionary for them.
fn dictionary_language(code: f64) -> Option<&'static str> {
    Some(match code {
        0.0 => "en-US",
        1.0 => "fi",
        2.0 => "fr",
        3.0 => "fr-CA",
        4.0 | 5.0 | 42.0 => "de",
        6.0 | 44.0 => "de-CH",
        7.0 => "it",
        8.0 => "nb",
        9.0 => "nn",
        10.0 => "pt",
        11.0 => "pt-BR",
        12.0 => "es",
        13.0 => "sv",
        14.0 => "en-GB",
        15.0 | 43.0 => "nl",
        16.0 => "da",
        17.0 => "ca",
        18.0 => "ru",
        19.0 => "uk",
        20.0 => "bg",
        21.0 => "sr",
        22.0 => "cs",
        23.0 => "pl",
        24.0 => "ro",
        25.0 => "el",
        26.0 => "tr",
        27.0 => "is",
        28.0 => "hu",
        29.0 => "zh",
        30.0 => "ja",
        39.0 => "ar",
        41.0 => "fa",
        49.0 => "hi",
        50.0 => "mr",
        51.0 => "bn",
        52.0 => "pa",
        53.0 => "gu",
        54.0 => "or",
        55.0 => "ta",
        56.0 => "te",
        57.0 => "kn",
        58.0 => "ml",
        _ => return None,
    })
}

/// The number of dictionary language `tag` (a BCP 47 tag as [`dictionary_language`] gives it), the
/// lowest where several numbers give one tag. `None` for a tag no number gives.
pub fn dictionary_language_code(tag: &str) -> Option<u8> {
    (0..=u8::MAX).find(|code| dictionary_language(f64::from(*code)) == Some(tag))
}

/// Share `share` of a justification option (1.0 is 100%) in percent, to four decimals, so the
/// file's 1.2 is the default 120% exactly.
pub fn justification_percent(share: f64) -> f64 {
    (share * 1e6).round() / 1e4
}

/// The automatic kerning of a character style (its key 11).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum AutoKerning {
    /// 0: none. The characters are spaced by their widths, as with a Kerning of 0.
    Off,
    /// 1, no key or any other value: the font's own pairs, and the font's proportional widths for
    /// East Asian characters ([`CharStyle::proportional_metrics`]).
    #[default]
    Metrics,
    /// 2: from the shapes of the characters ([`CharStyle::optical_kerning`]).
    Optical,
    /// 3: the font's own pairs for Roman type only. East Asian characters keep their full widths.
    Roman,
}

/// The automatic kerning key 11 of a character style (`v`) gives. The scripting reference numbers
/// the methods 0 none, 1 automatic, 2 optical and 3 metrics for Roman type only
/// (<https://web.archive.org/web/20170621180804/https://wwwimages.adobe.com/content/dam/Adobe/en/devnet/illustrator/sdk/CC2015_3/Illustrator%20VBScript%20Reference.pdf>,
/// page 255). The lines that files hold for Japanese type with automatic kerning are as wide as the
/// font's proportional widths make them. A key the run itself carries wins over its styles' even
/// when it is not one of these.
fn auto_kerning(v: Option<&Val>) -> AutoKerning {
    match v.and_then(Val::num) {
        Some(0.0) => AutoKerning::Off,
        Some(2.0) => AutoKerning::Optical,
        Some(3.0) => AutoKerning::Roman,
        _ => AutoKerning::Metrics,
    }
}

/// Insert Aki Left or Right as key `v` of a character style gives it, in 1/1000 em (the unit the
/// scripting reference gives `aki left` and `aki right`), 0 to [`MAX_AKI`]. A negative value, one
/// that is not a finite number, or no key is 0: no space added. A key the run itself carries wins
/// over its styles' even when it is not a number, so a bad value never shows a style's.
fn aki(v: Option<&Val>) -> f64 {
    v.and_then(Val::num).filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, |v| v.min(MAX_AKI))
}

/// The longest font version string read from a font record: name ID 5 strings are short (`Version
/// 7.200`, or with the tools that built the font, some 80 characters).
const MAX_FONT_VERSION: usize = 256;

/// The version a font record's key 5 gives `v`, as the reader takes it: `None` when it is empty or
/// longer than [`MAX_FONT_VERSION`] bytes. The `.ai` save checks a record it writes against this.
pub fn record_version(v: &str) -> Option<&str> {
    (!v.is_empty() && v.len() <= MAX_FONT_VERSION).then_some(v)
}

/// A font as type is set in it: family, style, the version it names and the PostScript name it
/// keeps ([`super::text::document_font_kept`]).
type Font = (String, String, Option<String>, Option<String>);

/// A font of a text document's font list, as its record (a `CoolTypeFont`) names it.
#[derive(Debug, Default)]
struct DocFont {
    /// Key 0: the full PostScript name for font and page-width lookups.
    name: String,
    /// The record's name exceeds the limit for names copied into styles ([`super::ai::font_name`]).
    cut: bool,
    /// Key 5, when the record keeps it: the font's version string (name ID 5), which tells installed
    /// copies of one font apart.
    version: Option<String>,
    /// The widths the file's page gives the font's characters, when it has them
    /// ([`Texts::with_page_widths`]). They tell copies apart and can pick the only matching face
    /// of a given version when the search is complete. Every record of the font shares them.
    widths: Option<Arc<vectorcraft_pdf::FontWidths>>,
    /// [`Self::font`]'s answer, found once for every run that names the record, and shared by the
    /// records of the same name and version, which give the same answer.
    font: Arc<std::sync::OnceLock<Font>>,
}

impl DocFont {
    /// Resolves the installed font by its full name and limits the fallback name that styles copy.
    fn font(&self) -> &Font {
        self.font.get_or_init(|| {
            super::text::document_font_with_fallback(&self.name, self.version.as_deref(), self.widths.as_deref(), super::ai::font_name(&self.name))
        })
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`Texts::read`] has read a text document on this thread.
    pub(super) static TEXTS_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many stories [`Texts::story`] was asked for on this thread.
    pub(super) static STORIES_DECODED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many values [`Val::num`] was asked to read as a number on this thread.
    static NUMBERS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A paragraph or character run of a story: its characters and its entry, a sheet's place or a
/// dictionary.
type Entry<'a> = (usize, Option<&'a Val>);

/// The text document of an editing copy.
pub(super) struct Texts {
    stories: Vec<Val>,
    fonts: Vec<DocFont>,
    /// The character and paragraph styles a story starts from.
    defaults: Val,
    para_defaults: Val,
    /// The document's character styles (`[Normal Character Style]` first), each a name, the
    /// character style it is based on (key 5, an index into these) and its attributes (key 6).
    char_sheets: Vec<Val>,
    char_style_names: Vec<Option<String>>,
    /// The document's paragraph styles (`[Normal Paragraph Style]` first), each a name, its
    /// attributes (key 5) and the paragraph style it is based on (key 6, an index into these).
    para_sheets: Vec<Val>,
    /// The unique names at their ATE sheet indices; duplicates are left unbound.
    para_style_names: Vec<Option<String>>,
    frames: Vec<Val>,
    /// The paints characters take in place of their colours, by the name of the art style that
    /// gives each ([`Self::with_paints`]). The characters that name a style share its paint.
    paints: HashMap<String, Arc<TypePaint>>,
    /// The colour of a fill whose paint is missing or can't be read ([`Self::with_default_black`]).
    default_black: Color,
    /// The document's Kinsoku sets (key 4 of its resources), in order, each by its name (key 0):
    /// Hard or Soft, `None` for any other set.
    kinsoku_sets: Vec<Option<Kinsoku>>,
    /// The document's Mojikumi sets (key 3 of its resources), in order, each by its name (key 0):
    /// a set VectorCraft has, `None` for any other set.
    mojikumi_sets: Vec<Option<Mojikumi>>,
    /// The document's Superscript, Subscript and Small Caps proportions (its settings' keys 3 to 7).
    scripts: Scripts,
}

/// The type proportions of a text document's settings (key 0 of its objects): Superscript size
/// and position (keys 3 and 4), Subscript size and position (5 and 6) and Small Caps size (7), each
/// a fraction of the font size. Held in percent, in the ranges Document Setup takes
/// ([`DocSetup::keep_in_range`]). A key that is missing or not a finite number keeps Document
/// Setup's default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scripts {
    superscript: vectorcraft_doc::ScriptMetrics,
    subscript: vectorcraft_doc::ScriptMetrics,
    small_caps: f64,
}

impl Default for Scripts {
    fn default() -> Self {
        let d = DocSetup::default();
        Scripts { superscript: d.superscript, subscript: d.subscript, small_caps: d.small_caps_size }
    }
}

impl Scripts {
    /// The proportions of the text document's settings `settings`.
    fn read(settings: Option<&Val>) -> Scripts {
        let mut s = DocSetup::default();
        let pct = |k: &str, v: &mut f64| {
            // To six decimals of a percent, the eight decimals of a fraction a file writes.
            if let Some(n) = settings.and_then(|d| d.get(k)).and_then(Val::num).filter(|n| n.is_finite() && n.abs() < 1e6) {
                *v = (n * 1e8).round() / 1e6;
            }
        };
        pct("3", &mut s.superscript.size);
        pct("4", &mut s.superscript.position);
        pct("5", &mut s.subscript.size);
        pct("6", &mut s.subscript.position);
        pct("7", &mut s.small_caps_size);
        s.keep_in_range();
        Scripts { superscript: s.superscript, subscript: s.subscript, small_caps: s.small_caps_size }
    }

    /// Sets the Superscript, Subscript and Small Caps proportions of Document Setup `setup` to these.
    pub(super) fn apply(&self, setup: &mut DocSetup) {
        setup.superscript = self.superscript;
        setup.subscript = self.subscript;
        setup.small_caps_size = self.small_caps;
    }
}

impl Texts {
    /// The document's Superscript, Subscript and Small Caps proportions.
    pub(super) fn scripts(&self) -> Scripts {
        self.scripts
    }

    /// The text document with its characters painted by `paints`: the paints of the editing data's
    /// art styles that are one paint, a pattern or gradient placed in art space or a colour linked
    /// to its swatch, by the style's name. A run's fill or stroke (key 53 or 54) is a paint whose
    /// key 0 is a colour (grey, RGB or CMYK) and whose key 5 names the art style that paints it. In
    /// users' files (used locally, never committed), such a style is one paint, always its fill's,
    /// for a run's stroke too:
    /// - a process colour, which key 0 already has;
    /// - a spot ink or a global process colour at a tint (`c m y k (name) tint x`, `Xx`, `Xk`),
    ///   whose process values at that tint are all key 0 keeps: the name and the tint are only in
    ///   the style, so the type keeps its ink only when it takes the style's paint;
    /// - a pattern, whose key 0 is black (`/0 0 /1 [ 1 0 ]`). Its matrix is in art space, as a
    ///   path's pattern fill has it: the files' own pages tile the type with the matrix a path's
    ///   fill would get there. In a symbol's art, art space is the one the type's own place, the
    ///   gradients and the images of the art are written in, y up about the symbol's own axes.
    ///
    /// A gradient whose instance in the style has a matrix of its own (`Xm`, `Bm`) is placed by it
    /// in art space the same way, as a path's gradient fill is.
    ///
    /// The paints share the room the file has for the copies its text objects' runs keep
    /// ([`TypePaint::copy`]).
    pub(super) fn with_paints(self, paints: HashMap<String, Arc<TypePaint>>) -> Texts {
        Texts { paints, ..self }
    }

    /// What `f` makes from the stories, the type it makes being measured and dropped: the paints that
    /// type takes leave the file's room as it was ([`TypePaint::measured`]).
    pub(super) fn measured<T>(&self, f: impl FnOnce() -> T) -> T {
        match self.paints.values().next() {
            Some(paint) => paint.measured(f),
            None => f(),
        }
    }

    /// The room that the file has now for the paints of its type. `None` without such paints.
    pub(super) fn paint_room(&self) -> Option<PaintRoom> {
        self.paints.values().next().map(|paint| paint.paint_room())
    }

    /// Puts that room back to `room` ([`Self::paint_room`]), where the type made since is dropped.
    pub(super) fn set_paint_room(&self, room: Option<PaintRoom>) {
        if let (Some(paint), Some(room)) = (self.paints.values().next(), room) {
            paint.set_paint_room(room);
        }
    }

    /// The text document with `default_black`, the black of the document it is read into, as the
    /// colour of characters whose fill is on but has no paint that can be read. It is RGB black
    /// until this sets it.
    pub(super) fn with_default_black(self, default_black: Color) -> Texts {
        Texts { default_black, ..self }
    }

    /// Adds the warning to `notes`, once, when a run or a named character style of the file has gone
    /// without the paint of its art style for want of room (so far: making either takes it).
    pub(super) fn note_paints_left_out(&self, notes: &mut Vec<String>) {
        if self.paints.values().any(|p| p.left_out()) {
            note_once(notes, super::ai::TYPE_PAINTS_LEFT_OUT);
        }
    }

    /// The text document with the widths `page` (the file's page, [`vectorcraft_pdf::PageWidths`])
    /// gives the characters of its fonts, by each record's PostScript name. When a record gives a
    /// version, the widths can select the only matching face of that version in a complete search.
    /// Without a version, the first face matching the widths can be used ([`super::text::postscript_face`]).
    pub(super) fn with_page_widths(mut self, page: &vectorcraft_pdf::PageWidths) -> Texts {
        for f in &mut self.fonts {
            f.widths = page.widths(super::text::bare_name(&f.name)).cloned();
        }
        self
    }

    /// The named character sheets with the attributes ([`CHAR_STYLE_ATTRS`]) that each and the
    /// sheets it is based on set ([`set_by`]), at the values type in the style has and the scales
    /// [`Self::paragraph_style_defs`] takes, in data that VectorCraft wrote or not (`own_data`). In
    /// other data, a style that gives a stroke without a weight sets the weight that type in it has in
    /// a paragraph of the Normal style, at the own scale of the style. Where its type is in paragraphs
    /// that hide the weight ([`ParaWeight::Hidden`]), it sets the one that type in the first of them has.
    /// It leaves the weight to the definitions under it where they give that one
    /// ([`Self::weights_under`]), and to the paragraphs where its type is in some that give a weight.
    /// `paragraph_scales` has the own scales of the paragraph styles.
    pub(super) fn character_style_defs(
        &self,
        scale: f64,
        own_scales: &HashMap<String, f64>,
        paragraph_scales: &HashMap<String, f64>,
        unlinked: f64,
        own_data: bool,
        notes: &mut Vec<String>,
    ) -> Vec<TextStyleDef> {
        let under = if own_data { WeightsUnder::default() } else { self.weights_under(own_scales, paragraph_scales, unlinked) };
        let says = |run: Option<&Val>| {
            if own_data { ParaWeight::of(&self.para_characters(run)) } else { self.weight_over_normal(run, &under.rescaled) }
        };
        let weights: Vec<_> = self.para_sheets.iter().map(|sheet| says(Some(sheet))).collect();
        let given = weights.contains(&Some(ParaWeight::Given));
        let hidden = weights.contains(&Some(ParaWeight::Hidden)) || !under.rescaled.is_empty();
        // Any paragraph style can be under a character style. Where some give a weight, a style that sets one itself
        // would hide it, so only the styles of type over a hidden weight do.
        let over_hidden = LazyCell::new(|| self.char_sheets_over(|run| says(run) == Some(ParaWeight::Hidden)));
        // A paragraph can also give a weight that no paragraph style has.
        let over_given = LazyCell::new(|| self.char_sheets_over(|run| says(run) == Some(ParaWeight::Given)));
        let normal_paragraph = self.para_characters(None);
        self.char_sheets
            .iter()
            .zip(&self.char_style_names)
            .enumerate()
            .filter_map(|(index, (sheet, name))| {
                let name = name.as_ref()?;
                let own_scale = style_scale(name, NORMAL_CHAR_STYLE, own_scales, unlinked);
                let set = set_by(sheet, &self.char_sheets, MAX_SHEETS_BASED_ON, "6", |s| sheet_index(based_on_char(s), &self.char_sheets));
                let mut style = self.character_style(Some(sheet), MAX_SHEETS_BASED_ON, &[]);
                let normal = name == NORMAL_CHAR_STYLE;
                let hiding = if hidden { over_hidden.get(&index) } else { None };
                if !normal && style.stroke.is_some() {
                    // A style that leaves it to the paragraph whether type has a stroke can have none in one of the two.
                    let paragraphs = hiding.map(|run| self.para_characters(*run)).into_iter().chain([normal_paragraph.clone()]);
                    let mut styles = paragraphs.map(|given| self.character_style(Some(sheet), MAX_SHEETS_BASED_ON, &given));
                    style.stroke_width = styles.find(|s| s.stroke.is_some()).map_or(style.stroke_width, |s| s.stroke_width);
                }
                let over_hidden = hidden && (!given || hiding.is_some());
                let inherits_weight = if own_data {
                    self.own_style_leaves_weight(over_hidden)
                } else {
                    // A weight that a paragraph gives is at the scale of its type.
                    let own = style.stroke_width * own_scale;
                    !over_hidden && under.normal.is_some_and(|weight| same_scale(weight, own) || over_given.contains_key(&index))
                };
                let attrs = set_char_attrs(style, &set, scale * own_scale, scale, normal, inherits_weight && !normal, notes)?;
                (!attrs.is_empty() || !normal).then(|| TextStyleDef::new(name, attrs))
            })
            .collect()
    }

    /// The weights of a stroke in the definitions that other styles are over, in data that VectorCraft
    /// didn't write. `character_scales` and `paragraph_scales` have the own scales of the styles, and
    /// `unlinked` is that of the others ([`style_scale`]). The sheets of other apps' files can give type
    /// in the Normal style a weight that its definition lacks ([`Self::normal_style_has_weight`]).
    fn weights_under(&self, character_scales: &HashMap<String, f64>, paragraph_scales: &HashMap<String, f64>, unlinked: f64) -> WeightsUnder {
        let character = self
            .normal_style_has_weight()
            .then(|| self.style(None).stroke_width * style_scale(NORMAL_CHAR_STYLE, NORMAL_CHAR_STYLE, character_scales, unlinked));
        // The weight in the definition of a paragraph style whose sheets set `set`, over definitions that give `under`.
        let weight_of = |sheet: &Val, name: &Option<String>, set: &[&Val], under: Option<f64>| {
            let style = self.character_style(None, 0, &self.para_characters(Some(sheet)));
            let own = style.stroke_width * style_scale(name.as_ref()?, NORMAL_PARA_STYLE, paragraph_scales, unlinked);
            let inherits = under.is_some_and(|under| same_scale(under, own));
            let has_one = set.iter().any(|given| given.get("63").is_some()) || adds_weight(set, style.stroke.is_some(), inherits);
            has_one.then_some(own)
        };
        let sheets = || self.para_sheets.iter().zip(&self.para_style_names);
        let normal = sheets().next().and_then(|(sheet, name)| weight_of(sheet, name, &self.para_characters(None), character)).or(character);
        let rescaled = sheets().enumerate().skip(1).filter_map(|(index, (sheet, name))| {
            let set = self.characters_over_normal(Some(sheet));
            (ParaWeight::of(&set).is_none() && weight_of(sheet, name, &set, normal).is_some()).then_some(index)
        });
        WeightsUnder { character, normal, rescaled: rescaled.collect() }
    }

    /// What the paragraph run or sheet `run` says of the weight of a stroke by its own attributes and its
    /// styles over the Normal paragraph style, where the definitions of the sheets at `rescaled` have a
    /// weight of their own ([`WeightsUnder::rescaled`]). The Normal paragraph style counts only where it
    /// hides the weight: [`WeightsUnder::normal`] has the one that it gives.
    fn weight_over_normal(&self, run: Option<&Val>, rescaled: &HashSet<usize>) -> Option<ParaWeight> {
        let sheet = || sheet_index(run, &self.para_sheets).or_else(|| run.and_then(based_on_para));
        ParaWeight::of(&self.characters_over_normal(run))
            .or_else(|| sheet().filter(|index| rescaled.contains(index)).map(|_| ParaWeight::Hidden))
            .or_else(|| ParaWeight::of(&self.para_characters(None)).filter(|weight| *weight == ParaWeight::Hidden))
    }

    /// The places of the character sheets that type has in paragraphs that `says` accepts, each given as its
    /// run, in any story, with the run of the first such paragraph. An empty story has the style of its first run.
    fn char_sheets_over<'a>(&'a self, says: impl Fn(Option<&'a Val>) -> bool) -> HashMap<usize, Option<&'a Val>> {
        // Characters past the last paragraph run have the Normal paragraph style's attributes.
        let normal = says(None).then_some(None);
        let mut found = HashMap::new();
        let mut find = |sheet: Option<usize>, over: Option<Option<&'a Val>>| {
            if let (Some(sheet), Some(run)) = (sheet, over) {
                found.entry(sheet).or_insert(run);
            }
        };
        for story in &self.stories {
            let Some(text) = story.get("0").and_then(|s| s.get("0")).and_then(Val::str) else { continue };
            let (Some(paras), Some(runs)) = (run_entries(story, "5"), run_entries(story, "6")) else { continue };
            let mut paras = paras.into_iter().filter(|(n, _)| *n > 0).map(|(n, run)| (n, says(run).then_some(run)));
            let (mut left, mut over) = paras.next().unwrap_or((usize::MAX, normal));
            // The return that ends the last paragraph is no type ([`Story::made_node`]).
            let typed = text.strip_suffix('\r').unwrap_or(text).chars().count();
            // Runs stop at the end of the text, and the last one takes what is left of it ([`Self::char_runs`]).
            let (mut remaining, last) = (typed, runs.len().saturating_sub(1));
            for (at, (n, run)) in runs.into_iter().enumerate() {
                let mut rest = if at == last { remaining } else { n.min(remaining) };
                remaining -= rest;
                let sheet = run.and_then(|run| sheet_index(based_on_char(run), &self.char_sheets));
                if typed == 0 && at == 0 {
                    find(sheet, over);
                }
                while rest > 0 {
                    if left == 0 {
                        (left, over) = paras.next().unwrap_or((usize::MAX, normal));
                    }
                    find(sheet, over);
                    let piece = rest.min(left);
                    (rest, left) = (rest - piece, left - piece);
                }
            }
        }
        found
    }

    /// Does a style whose sheet gives a stroke without a weight leave the weight to the styles under it, in
    /// data that VectorCraft wrote? It does, except over a paragraph style that takes the weight of the
    /// Normal style away (`hidden`: [`ParaWeight::Hidden`] of one that is under it, or can be).
    fn own_style_leaves_weight(&self, hidden: bool) -> bool {
        !(hidden && self.normal_style_has_weight())
    }

    /// Does the Normal character style set the stroke weight ([`set_char_attrs`])? It does with a stroke, when its
    /// sheet gives the stroke or the weight: one that only the document's defaults give isn't in the style.
    fn normal_style_has_weight(&self) -> bool {
        let given = self.char_sheets.first().and_then(|sheet| sheet.get("6"));
        given.is_some_and(|set| ["54", "57", "63"].iter().any(|key| set.get(key).is_some())) && self.style(None).stroke.is_some()
    }

    /// The unique named paragraph styles with the attributes ([`PARA_STYLE_ATTRS`]) that each and
    /// the sheets it is based on set ([`set_by`]), at the values paragraphs in the style have and the
    /// scale of the text's effective paragraph styles: `scale` (the document's art scale) times the
    /// style's own ([`style_scale`]). The Normal style has every attribute, the document's defaults
    /// for those its sheet doesn't set. A duplicate name is not safely applicable. The character
    /// attributes that the sheets set (key 32) are read as those of a character sheet are
    /// ([`set_char_attrs`]), at the values type in the paragraph style alone has. The own scales of
    /// the character styles, `character_scales`, tell that of the Normal one. In data that VectorCraft
    /// didn't write (`own_data`), a style that gives a stroke without a weight leaves the weight to the
    /// Normal styles where their definitions give the one that type in it has at its own scale
    /// ([`Self::weights_under`]), and sets that weight where they give another or none. The warnings on
    /// the styles that [`MAX_PARA_STYLE_TABS`] leaves out, and on the tab stops and the Kinsoku and
    /// Mojikumi sets that the others lose, are added to `notes`, also for a style that no text uses.
    pub(super) fn paragraph_style_defs(
        &self,
        scale: f64,
        own_scales: &HashMap<String, f64>,
        character_scales: &HashMap<String, f64>,
        unlinked: f64,
        own_data: bool,
        notes: &mut Vec<String>,
    ) -> Vec<TextStyleDef> {
        let normal = self.para(None);
        let under = if own_data { WeightsUnder::default() } else { self.weights_under(character_scales, own_scales, unlinked) };
        // A paragraph style is over the Normal one alone.
        let hidden = ParaWeight::of(&self.para_characters(None)) == Some(ParaWeight::Hidden);
        let single_word = |para: &Para| para_style(para, 1.0).justification.single_word;
        // The names that [`Self::bound_named_paragraph_tabs`] took out.
        let given = style_names(&self.para_sheets, NORMAL_PARA_STYLE);
        if given.iter().zip(&self.para_style_names).any(|(given, kept)| given.is_some() && kept.is_none()) {
            note_once(notes, PARA_STYLES_LEFT_OUT);
        }
        self.para_sheets
            .iter()
            .zip(&self.para_style_names)
            .filter_map(|(sheet, name)| {
                let name = name.as_ref()?;
                let own_scale = style_scale(name, NORMAL_PARA_STYLE, own_scales, unlinked);
                let para = self.para(Some(sheet));
                let mut attrs = para_style(&para, scale * own_scale).style_attrs();
                let set = set_by(sheet, &self.para_sheets, MAX_SHEETS_BASED_ON + 1, "5", based_on_para);
                if name != NORMAL_PARA_STYLE {
                    let sets = |keys: &[&str]| keys.iter().any(|key| set.iter().any(|features| features.get(key).is_some()));
                    // VectorCraft can write key 20 alone to preserve Normal's alignment in either direction.
                    let turned = matches!(para.single_word, Some(0 | 1)) && para.rtl != normal.rtl;
                    let options = sets(&["7", "17", "18", "19"]) || single_word(&para) != single_word(&normal);
                    attrs.retain(|field, _| {
                        if turned && field == "justification" {
                            return options || (!own_data && sets(&["20"]));
                        }
                        PARA_STYLE_ATTRS.iter().any(|(keys, fields)| fields.contains(&field.as_str()) && sets(keys))
                    });
                }
                for (left_out, field, note) in [
                    (para.tabs_truncated, "tabs", TABS_LEFT_OUT),
                    (para.kinsoku_custom, "kinsoku", KINSOKU_SETS_LEFT_OUT),
                    (para.mojikumi_custom, "mojikumi", MOJIKUMI_SETS_LEFT_OUT),
                ] {
                    if left_out && attrs.contains_key(field) {
                        note_once(notes, note);
                    }
                }
                let mut def = TextStyleDef::new(name, attrs);
                let characters: Vec<&Val> = set.iter().filter_map(|features| features.get("32")).collect();
                if !characters.is_empty() {
                    let given = self.para_characters(Some(sheet));
                    let style = self.character_style(None, 0, &given);
                    let inherits_weight = if own_data {
                        self.own_style_leaves_weight(hidden)
                    } else {
                        let under = if name == NORMAL_PARA_STYLE { under.character } else { under.normal };
                        under.is_some_and(|under| same_scale(under, style.stroke_width * own_scale))
                    };
                    def.char_attrs = set_char_attrs(style, &characters, scale * own_scale, scale, false, inherits_weight, notes).unwrap_or_default();
                }
                Some(def)
            })
            .collect()
    }

    /// The attributes (key 5) of the paragraph run or sheet `run`, a direct sheet index or a
    /// dictionary, then those of the sheets it is based on, then those of `[Normal Paragraph Style]`.
    fn para_chain<'a>(&'a self, run: Option<&'a Val>) -> Vec<&'a Val> {
        let direct_sheet = run.and_then(Val::num).filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as usize);
        let mut chain = vec![];
        let mut at = direct_sheet.and_then(|i| self.para_sheets.get(i)).or(run);
        for _ in 0..=MAX_SHEETS_BASED_ON {
            let Some(style) = at else { break };
            chain.extend(style.get("5"));
            at = based_on_para(style).and_then(|i| self.para_sheets.get(i));
        }
        chain.extend(self.para_sheets.first().and_then(|s| s.get("5")));
        chain
    }

    /// The character attributes (key 32) that the paragraph run or sheet `run` gives its type, the
    /// nearest first: its own, then those of the sheets it is based on, then those of
    /// `[Normal Paragraph Style]`.
    fn para_characters<'a>(&'a self, run: Option<&'a Val>) -> Vec<&'a Val> {
        self.para_chain(run).into_iter().filter_map(|features| features.get("32")).filter(|c| matches!(c, Val::Dict(d) if !d.is_empty())).collect()
    }

    /// [`Self::para_characters`] without those of `[Normal Paragraph Style]`.
    fn characters_over_normal<'a>(&'a self, run: Option<&'a Val>) -> Vec<&'a Val> {
        let normal = self.para_characters(None);
        let mut given = self.para_characters(run);
        given.retain(|c| !normal.iter().any(|n| std::ptr::eq(*n, *c)));
        given
    }

    /// Omits a character key from `[Normal Paragraph Style]` when every key in its group that the
    /// style sets matches the document's defaults (`/1 /3`). Ungrouped keys are compared individually.
    /// Omitted keys fall back to `[Normal Character Style]` in the style definition and text runs.
    /// VectorCraft's own rule: a value the document starts with is not a setting of the style.
    fn leave_out_default_characters(&mut self) {
        /// Character keys that work together to set leading, fill, stroke, and OpenType features.
        const GROUPS: [&[&str]; 4] = [&["4", "5"], &["53", "56", "59"], &["54", "57", "60", "61", "62", "63", "64"], open_type::KEYS];

        let Some(defaults) = self.para_defaults.get("32") else { return };
        let normal = self.para_sheets.first_mut().and_then(|sheet| sheet.get_mut("5")).and_then(|features| features.get_mut("32"));
        if let Some(Val::Dict(given)) = normal {
            let is_default = |key: &str, value: &Val| match key {
                // Overprint is off where the defaults don't have it, and a value that isn't a Boolean sets nothing.
                "59" | "60" => value.flag().is_none_or(|on| on == defaults.get(key).and_then(Val::flag).unwrap_or(false)),
                _ => defaults.get(key) == Some(value),
            };
            let omit_groups = GROUPS.map(|group| group.iter().all(|&key| given.get(key).is_none_or(|value| is_default(key, value))));
            given.retain(|key, value| {
                if let Some(index) = GROUPS.iter().position(|group| group.contains(&key.as_str())) {
                    !omit_groups[index]
                } else {
                    !is_default(key, &*value)
                }
            });
        }
    }

    /// The styles of a story's character runs `runs` in its paragraph runs `paras`, each its
    /// characters and its entry. With paragraph character attributes ([`Self::para_characters`]),
    /// runs split at changes in those attributes and stop at `chars`. The last run takes any
    /// remaining characters, and an empty story keeps the first run's style if present.
    fn char_runs(&self, runs: &[Entry<'_>], paras: &[Entry<'_>], chars: usize) -> Vec<(usize, Style)> {
        // The characters in a row that paragraphs give the same attributes.
        let same = |a: &[&Val], b: &[&Val]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| std::ptr::eq(*a, *b));
        let mut stretches: Vec<(usize, Vec<&Val>)> = vec![];
        for (n, run) in paras {
            let given = self.para_characters(*run);
            match stretches.last_mut() {
                Some((chars, last)) if same(last, &given) => {
                    *chars = chars.saturating_add(*n);
                }
                _ => stretches.push((*n, given)),
            }
        }
        // Characters past the last paragraph run have the Normal paragraph style's attributes.
        let normal = self.para_characters(None);
        if normal.is_empty() && stretches.iter().all(|(_, given)| given.is_empty()) {
            return runs.iter().map(|(n, run)| (*n, self.style(*run))).collect();
        }
        // The Normal attributes also cover a final stretch with the same attributes.
        if stretches.last().is_some_and(|(_, given)| same(given, &normal)) {
            stretches.pop();
        }
        let mut paras = stretches.iter().map(|(n, given)| (*n, given.as_slice()));
        let (mut left, mut given): (usize, &[&Val]) = (0, &[]);
        let covered = runs.iter().fold(0usize, |all, (n, _)| all.saturating_add(*n));
        let left_over = runs.last().filter(|_| covered < chars).map(|(_, run)| (chars - covered, *run));
        let mut out = vec![];
        let mut remaining = chars;
        for (n, run) in runs.iter().copied().chain(left_over) {
            if remaining == 0 && !out.is_empty() {
                break;
            }
            let mut rest = n.min(remaining);
            remaining -= rest;
            loop {
                while left == 0 {
                    (left, given) = paras.next().unwrap_or((usize::MAX, normal.as_slice()));
                }
                let piece = rest.min(left);
                out.push((piece, self.character_style(run, MAX_SHEETS_BASED_ON + 1, given)));
                (rest, left) = (rest - piece, left - piece);
                if rest == 0 {
                    break;
                }
            }
        }
        out
    }

    /// Omit definitions that exceed the catalog tab budget and keep affected text formatted locally.
    fn bound_named_paragraph_tabs(&mut self, mut budget: usize) {
        for index in 0..self.para_sheets.len() {
            if self.para_style_names[index].is_none() {
                continue;
            }
            let mut tabs = self.para(Some(&self.para_sheets[index])).tabs;
            if spend_tabs(&mut tabs, &mut budget) {
                self.para_style_names[index] = None;
            }
        }
    }

    /// The text document in the editing copy `data`, if it has one that can be read.
    pub(super) fn read(data: &[u8]) -> Option<Texts> {
        #[cfg(test)]
        TEXTS_READS.set(TEXTS_READS.get() + 1);
        let (packed, _) = packed_document(data)?;
        // ASCII85 makes at most four bytes of a character (`z`): more than this would be over `MAX_BYTES`.
        if packed.len() > MAX_BYTES / 4 {
            return None;
        }
        // Each line after the first starts with a `%`, and the end may be split across two of them.
        let packed: String = String::from_utf8_lossy(packed)
            .split(['\r', '\n'])
            .enumerate()
            .map(|(i, l)| if i > 0 { l.strip_prefix('%').unwrap_or(l) } else { l })
            .collect::<String>()
            .trim_start_matches([' ', ','])
            .to_string();
        let bytes = crate::ps::ascii85_decode(&packed)?;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let doc = names::numbered(read(&bytes)?);
        // Records of one name and version share their answer.
        let mut answers: HashMap<(&str, Option<&str>), Arc<std::sync::OnceLock<Font>>> = HashMap::new();
        let fonts = doc
            .get("0")?
            .get("1")?
            .get("0")?
            .list()
            .iter()
            .map(|f| {
                let record = f.get("0").and_then(|f| f.get("0"));
                let text = |k: &str| record.and_then(|r| r.get(k)).and_then(Val::str);
                let name = text("0").unwrap_or_default();
                let cut = super::ai::font_name(name).len() < name.len();
                let version = text("5").and_then(record_version);
                let font = answers.entry((name, version)).or_default().clone();
                DocFont { name: name.to_string(), cut, version: version.map(str::to_string), widths: None, font }
            })
            .collect();
        drop(answers);
        let main = doc.get("1")?;
        main.get("1")?;
        main.get("2")?;
        doc.get("0")?.get("8")?.get("0")?;
        let sheets = |key: &str| -> Vec<Val> {
            let list = doc.get("0").and_then(|d| d.get(key)).and_then(|s| s.get("0")).map(Val::list).unwrap_or_default();
            list.iter().take(MAX_SHEETS).map(|s| s.get("0").cloned().unwrap_or(Val::Dict(BTreeMap::new()))).collect()
        };
        let char_sheets = sheets("5");
        let char_style_names = style_names(&char_sheets, NORMAL_CHAR_STYLE);
        let para_sheets = sheets("6");
        let para_style_names = style_names(&para_sheets, NORMAL_PARA_STYLE);
        let kinsoku_sets = kinsoku_sets(&doc);
        let mojikumi_sets = mojikumi_sets(&doc);
        // Every path is there (looked up above), so the stories, defaults and frames move out of the
        // document without a copy.
        let mut doc = doc;
        let mut main = doc.take("1")?;
        let scripts = Scripts::read(main.get("0"));
        let mut texts = Texts {
            stories: main.take("1")?.into_list(),
            fonts,
            defaults: main.take("2")?,
            para_defaults: main.take("3").unwrap_or(Val::Dict(BTreeMap::new())),
            char_sheets,
            char_style_names,
            para_sheets,
            para_style_names,
            frames: doc.take("0")?.take("8")?.take("0")?.into_list(),
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets,
            mojikumi_sets,
            scripts,
        };
        texts.bound_named_paragraph_tabs(MAX_PARA_STYLE_TABS);
        texts.leave_out_default_characters();
        if crate::ai_editing::last_lines_by_page(data) {
            texts.turn_last_lines();
        }
        for (frame, shift) in crate::ai_editing::line_shifts(data) {
            if let Some(Val::Dict(carries)) = texts.frames.get_mut(frame).and_then(|f| f.get_mut("0")?.get_mut("2"))
                && let Ok(json) = serde_json::to_string(&shift)
            {
                carries.insert(LINE_SHIFT.to_string(), Val::Str(json));
            }
        }
        Some(texts)
    }

    /// Gives the paragraphs and paragraph sheets of data with the sides of a justified paragraph's
    /// last line by the page ([`crate::ai_editing::last_lines_by_page`]) the numbers of key 0 that
    /// other files have: 3 and 4 are each other's in a right-to-left paragraph.
    fn turn_last_lines(&mut self) {
        // The number of a run or sheet with one of the two, a run's own where its sheet changes.
        let turned = |texts: &Texts, run: &Val| {
            let chain = texts.para_chain(Some(run));
            let pick = |k: &str| chain.iter().find_map(|s| s.get(k)).or_else(|| texts.para_defaults.get(k)).and_then(Val::num);
            let justify = pick("0").filter(|v| *v == 3.0 || *v == 4.0)?;
            Some(if pick("33") == Some(1.0) { 7.0 - justify } else { justify })
        };
        let set = |entry: &mut Val, justify: Option<f64>| {
            if let (Some(Val::Dict(features)), Some(justify)) = (entry.get_mut("5"), justify) {
                features.insert("0".into(), Val::Num(justify));
            }
        };
        let mut stories = std::mem::take(&mut self.stories);
        for story in &mut stories {
            let Some(Val::List(runs)) = story.get_mut("0").and_then(|s| s.get_mut("5")).and_then(|p| p.get_mut("0")) else { continue };
            for entry in runs.iter_mut().filter_map(|run| run.get_mut("0")?.get_mut("0")) {
                let justify = turned(self, entry);
                set(entry, justify);
            }
        }
        self.stories = stories;
        // A sheet that sets neither its alignment nor its direction takes Normal's.
        let own = |sheet: &Val| sheet.get("5").is_some_and(|features| features.get("0").or(features.get("33")).is_some());
        let sheets: Vec<Option<f64>> = self.para_sheets.iter().map(|sheet| turned(self, sheet).filter(|_| own(sheet))).collect();
        for (sheet, justify) in self.para_sheets.iter_mut().zip(sheets) {
            set(sheet, justify);
        }
    }

    /// Frame `i` of the document, if it is of a kind this reads.
    fn frame(&self, i: usize) -> Option<FrameKind> {
        let f = self.frames.get(i)?.get("0")?;
        let carries = f.get("2")?;
        // Key 2, the frame's matrix: it carries the frame's segments and its layout onto the canvas.
        // Type that is neither turned nor scaled has none (Illustrator 24 leaves it out): its frame
        // and layout are already where they go on the canvas.
        let matrix: [f64; 6] = match carries.get("2") {
            None => NO_MATRIX,
            Some(m) => m.nums_exact()?,
        };
        let segments = || -> Option<Vec<[f64; 8]>> {
            let n = f.get("1")?.get("0")?;
            // Whole segments, no more than the most read: checked before any of their numbers is.
            let len = n.list().len();
            if len == 0 || !len.is_multiple_of(8) || len / 8 > MAX_SEGMENTS {
                return None;
            }
            Some(n.nums()?.as_chunks::<8>().0.iter().map(|s| on_canvas(&matrix, s)).collect())
        };
        match frame_kind(carries) {
            POINT_FRAME => Some(FrameKind::Point(matrix)),
            1 => Some(FrameKind::Area(segments()?, AreaFrame::read(carries), matrix)),
            2 => {
                let range = carries.get("6").and_then(|r| r.first_nums(2)).unwrap_or_default();
                let segments = segments()?;
                let n = segments.len() as f64;
                let finite = |v: Option<&f64>| v.copied().filter(|v| v.is_finite());
                let (start, end) = if closed(&segments) {
                    // Round a closed path the end is written unwrapped (the start plus the run, so
                    // past the last segment), or wrapped the other way: both brackets are places on
                    // the loop.
                    let start = finite(range.first()).unwrap_or(0.0).rem_euclid(n);
                    (start, finite(range.get(1)).map_or(start, |e| e.rem_euclid(n)))
                } else {
                    let start = finite(range.first()).unwrap_or(0.0).clamp(0.0, n);
                    (start, finite(range.get(1)).unwrap_or(n).clamp(start, n))
                };
                Some(FrameKind::OnPath { segments, start, end, options: PathFrame::read(carries), matrix })
            }
            _ => None,
        }
    }

    /// Is frame `i` vertical type? Key 1 of what it carries: 2 vertical, 0 or none horizontal. Any
    /// other value is ignored: horizontal.
    fn frame_vertical(&self, i: usize) -> bool {
        let orientation = self.frames.get(i).and_then(|f| f.get("0")).and_then(|f| f.get("2")).and_then(|c| c.get("1"));
        orientation.and_then(Val::num) == Some(2.0)
    }

    /// How many frames story `i` flows through, and its size: its bytes of text and the path segments
    /// of those frames that are area type or type on a path, a frame named again counted again. Path
    /// data in a point type frame isn't read ([`Self::frame`]) and doesn't count. They are counted
    /// without decoding the story, so that its size can be held to a limit first. `None` for a story
    /// [`Self::story`] doesn't read for want of text or frames, or for too much text.
    pub(super) fn story_size(&self, i: usize) -> Option<(usize, usize)> {
        let s = self.stories.get(i)?;
        let text = s.get("0")?.get("0")?.str().filter(|t| t.len() <= MAX_STORY)?;
        let view = s.get("1")?.get("0")?.list();
        let segments = |f: &Val| {
            let frame = f.get("0").and_then(Val::num).and_then(|n| self.frames.get(n as usize)?.get("0"));
            let frame = frame.filter(|f| f.get("2").is_some_and(|carries| frame_kind(carries) != POINT_FRAME));
            frame.and_then(|f| f.get("1")?.get("0")).map_or(0, |n| n.list().len() / 8)
        };
        let frames = view.len().min(MAX_FRAMES);
        (frames > 0).then(|| (frames, view.iter().take(MAX_FRAMES).map(segments).fold(text.len(), usize::saturating_add)))
    }

    /// Story `i`, if its frames are of kinds this reads.
    pub(super) fn story(&self, i: usize) -> Option<Story> {
        #[cfg(test)]
        STORIES_DECODED.set(STORIES_DECODED.get() + 1);
        let s = self.stories.get(i)?;
        let text = s.get("0")?.get("0")?.str().filter(|t| t.len() <= MAX_STORY)?.to_string();
        let view = s.get("1")?;
        let indices: Vec<usize> =
            view.get("0")?.list().iter().take(MAX_FRAMES).map(|f| f.get("0").and_then(Val::num).map(|n| n as usize)).collect::<Option<_>>()?;
        let frames: Vec<FrameKind> = indices.iter().map(|n| self.frame(*n)).collect::<Option<_>>()?;
        if frames.is_empty() {
            return None;
        }
        // Threaded frames share one orientation: frames that differ aren't read.
        let vertical = indices.first().is_some_and(|n| self.frame_vertical(*n));
        if indices.iter().any(|n| self.frame_vertical(*n) != vertical) {
            return None;
        }
        // The first frame's layout, when the file keeps one: where its lines start. Without one, the
        // anchor of point type is its frame's point (key 0, where the layout's anchor is too).
        let point =
            indices.first().and_then(|n| self.frames.get(*n)).and_then(|f| f.get("0")).and_then(|f| f.get("0")).and_then(Val::nums_exact::<2>);
        let (mut anchor, mut lines, mut path_spacing) = (
            match point {
                Some([x, y]) if matches!(frames.first(), Some(FrameKind::Point(_))) => (x, y),
                _ => (0.0, 0.0),
            },
            vec![],
            None,
        );
        let (mut laid_out, mut spacing) = (vec![], None);
        if let Some(f) = view.get("2").and_then(|l| find_node(l, "F")) {
            // Vertical type on a path turns its glyphs across the path: their matrices don't give
            // the spacing.
            if let Some(FrameKind::OnPath { options, .. }) = frames.first()
                && !vertical
            {
                path_spacing = has_glyph_positions(f, options.effect).then(|| self::path_spacing(f, options.effect));
            }
            if let Some(a) = f.get("0").and_then(|a| a.get("0")).and_then(|a| a.first_nums(2))
                && let [x, y] = a.as_slice()
            {
                anchor = (*x, *y);
            }
            let mut found = vec![];
            find_nodes(f, "L", &mut found);
            laid_out = laid_out_lines(&found, &text);
            if frames.len() == 1 && !vertical {
                spacing = glyph_spacing(&found, &text);
            }
            for l in found {
                // [`Story::line_starts`] pairs these with the text's lines by index, so a line with a
                // segment still counts when an offset of either can't be read: that offset is zero.
                let [ox, oy] = l.get("0").and_then(|o| o.get("0")).and_then(Val::leading_nums::<2>).unwrap_or_default();
                let Some(seg) = l.get("6").map(Val::list).and_then(|c| c.iter().find(|c| c.is_node("S"))) else { continue };
                let [sx] = seg.get("0").and_then(|o| o.get("0")).and_then(Val::leading_nums::<1>).unwrap_or_default();
                lines.push((ox + sx, oy));
            }
        }
        // The story's paragraph runs (key 5) or character runs (key 6): the characters of each and its
        // entry, or one without an entry over the whole text.
        let entries = |key: &str| -> Option<Vec<Entry<'_>>> {
            let runs = run_entries(s, key)?;
            Some(if runs.is_empty() { vec![(text.chars().count(), None)] } else { runs })
        };
        let mut budget = MAX_STORY_TABS;
        let mut tabs_left_out = false;
        // Each paragraph copies its style's stops, so those past the budget are freed as it is read.
        let mut bounded = |mut p: Para| {
            tabs_left_out |= p.tabs_truncated | spend_tabs(&mut p.tabs, &mut budget);
            p
        };
        let para_runs = entries("5")?;
        let paras: Vec<(usize, Para)> = para_runs.iter().map(|(n, run)| (*n, bounded(self.para(*run)))).collect();
        let runs = self.char_runs(&entries("6")?, &para_runs, text.chars().count());
        let kerns = manual_kerning(s.get("0")?.get("8"));
        Some(Story {
            text,
            anchor,
            lines,
            laid_out,
            spacing,
            frames,
            paras,
            runs,
            kerns,
            path_spacing,
            vertical,
            tabs_left_out: tabs_left_out.into(),
        })
    }

    /// A paragraph run is a direct sheet index or a dictionary of its own attributes (key 5)
    /// and parent sheet (key 6). Missing attributes come from the sheet and its parents, then
    /// `[Normal Paragraph Style]`, then the document defaults.
    fn para(&self, run: Option<&Val>) -> Para {
        let sheet_index = |n: f64| (n >= 0.0 && n.fract() == 0.0).then_some(n as usize);
        let direct_sheet = run.and_then(Val::num).and_then(sheet_index);
        let chain = self.para_chain(run);
        let pick = |k: &str| chain.iter().find_map(|s| s.get(k)).or_else(|| self.para_defaults.get(k));
        let num = |k: &str| pick(k).and_then(Val::num).filter(|v| v.abs() < 1e5).unwrap_or(0.0);
        // The East Asian settings: the first value along the chain that can be read, so one that
        // can't be read takes the paragraph style's.
        let levels = || chain.iter().copied().chain(std::iter::once(&self.para_defaults));
        let choice = |k: &str| {
            levels().find_map(|s| match s.get(k) {
                Some(Val::Num(v)) if *v == 0.0 || *v == 1.0 || *v == 2.0 => Some(*v as u8),
                _ => None,
            })
        };
        let flag = |k: &str| levels().find_map(|s| s.get(k).and_then(Val::flag));
        // A set key's value: `/nil` gives `none`, an index one of `sets` (`None` inside for a set
        // VectorCraft doesn't have); `None` for a value that can't be read.
        fn set<T: Copy>(v: &Val, none: T, sets: &[Option<T>]) -> Option<Option<T>> {
            match v {
                Val::Name(n) if n == "nil" => Some(Some(none)),
                Val::Num(i) if *i >= 0.0 && i.fract() == 0.0 => sets.get(*i as usize).copied(),
                _ => None,
            }
        }
        // A set VectorCraft doesn't have takes the next level's; the first value that can be read
        // says whether the paragraph's own set is one of those.
        let kinsoku = |s: &Val| s.get("27").and_then(|v| set(v, Kinsoku::None, &self.kinsoku_sets));
        let mojikumi = |s: &Val| s.get("28").and_then(|v| set(v, Mojikumi::None, &self.mojikumi_sets));
        Para {
            style_name: direct_sheet
                .or_else(|| run.and_then(|style| style.get("6")).and_then(Val::num).and_then(sheet_index))
                .and_then(|i| self.para_style_names.get(i))
                .and_then(Clone::clone)
                .filter(|name| name != NORMAL_PARA_STYLE),
            kinsoku: levels().find_map(|s| kinsoku(s).flatten()),
            kinsoku_custom: levels().find_map(kinsoku).is_some_and(|k| k.is_none()),
            mojikumi: levels().find_map(|s| mojikumi(s).flatten()),
            mojikumi_custom: levels().find_map(mojikumi).is_some_and(|m| m.is_none()),
            kinsoku_type: choice("25").map(|v| match v {
                0 => KinsokuShoriType::PushInFirst,
                1 => KinsokuShoriType::PushOutFirst,
                _ => KinsokuShoriType::PushOutOnly,
            }),
            burasagari: choice("24").map(|v| match v {
                0 => Burasagari::None,
                1 => Burasagari::Standard,
                _ => Burasagari::Forced,
            }),
            bunri_kinshi: flag("23") == Some(true),
            roman_hanging: flag("21") == Some(true),
            kurikaeshi: flag("26") == Some(true),
            every_line: flag("29"),
            justify: pick("0").and_then(Val::num).map_or(0, |v| v.clamp(0.0, 6.0) as u8),
            rtl: pick("33").and_then(Val::num) == Some(1.0),
            first_indent: num("1"),
            left_indent: num("2"),
            right_indent: num("3"),
            space_before: num("4"),
            space_after: num("5"),
            hyphenate: !matches!(pick("9"), Some(Val::Bool(false))),
            auto_leading: pick("7").and_then(Val::num).filter(|v| v.is_finite() && *v > 0.0 && *v <= 5.0),
            // The length first: a run that leaves the key out inherits its style's list, so a long
            // one isn't walked again for every run.
            spacing: ["17", "18", "19"].map(|k| match pick(k).map(Val::list) {
                Some([a, b, c]) => Some([a.num()?, b.num()?, c.num()?]),
                _ => None,
            }),
            single_word: levels().find_map(|s| match s.get("20") {
                Some(Val::Num(v)) if [0.0, 1.0, 2.0, 6.0].contains(v) => Some(*v as u8),
                _ => None,
            }),
            hyphenation: {
                let d = HyphenationOptions::default();
                let count = |k: &str, lo: f64, hi: f64, or: u32| {
                    pick(k).and_then(Val::num).filter(|v| v.is_finite() && v.fract() == 0.0 && (lo..=hi).contains(v)).map_or(or, |v| v as u32)
                };
                HyphenationOptions {
                    words_longer_than: count("10", 1.0, 25.0, d.words_longer_than),
                    after_first: count("11", 1.0, 15.0, d.after_first),
                    before_last: count("12", 1.0, 15.0, d.before_last),
                    hyphen_limit: count("13", 0.0, 25.0, d.hyphen_limit),
                    zone: pick("14").and_then(Val::num).filter(|v| v.is_finite() && (0.0..=1296.0).contains(v)).unwrap_or(d.zone),
                    capitalized: match pick("15") {
                        Some(Val::Bool(b)) => *b,
                        _ => d.capitalized,
                    },
                }
            },
            tabs_truncated: pick("30").and_then(|t| t.get("0")).map(Val::list).is_some_and(|list| {
                let long = |t: &Val| t.get("2").and_then(Val::str).is_some_and(|leader| leader.chars().nth(TabStop::MAX_LEADER).is_some());
                list.len() > MAX_TABS || list.iter().any(long)
            }),
            tabs: {
                let list = pick("30").and_then(|t| t.get("0")).map(Val::list).unwrap_or_default();
                let mut tabs: Vec<TabStop> = list
                    .iter()
                    .take(MAX_TABS)
                    .filter_map(|t| {
                        let position = t.get("0").and_then(Val::num).filter(|p| (0.0..=MAX_TAB_POSITION).contains(p))?;
                        let align = match t.get("1").map(Val::num) {
                            None | Some(Some(0.0)) => TabAlign::Left,
                            Some(Some(1.0)) => TabAlign::Center,
                            Some(Some(2.0)) => TabAlign::Right,
                            Some(Some(3.0)) => TabAlign::Decimal,
                            _ => return None,
                        };
                        // The characters repeated across the tab, and the one a decimal stop aligns on.
                        let leader = t.get("2").and_then(Val::str).map(held_leader).unwrap_or_default();
                        let align_on = t.get("3").and_then(Val::str).and_then(|s| s.chars().next()).filter(|c| !c.is_control()).unwrap_or('.');
                        Some(TabStop { position, align, leader, align_on })
                    })
                    .collect();
                tabs.sort_by(|a, b| a.position.total_cmp(&b.position));
                tabs.dedup_by(|a, b| (a.position - b.position).abs() < 1e-6);
                tabs
            },
        }
    }

    /// A run's character style (`run`: its attributes, key 6, and the character style it is based
    /// on, key 5; or only the number of that style, for type without attributes of its own): its own
    /// keys, else those of its character style and the ones that is based on,
    /// else those of `[Normal Character Style]`, else the document's.
    fn style(&self, run: Option<&Val>) -> Style {
        self.character_style(run, MAX_SHEETS_BASED_ON + 1, &[])
    }

    /// [`Self::style`] of the run or sheet `entry` and `max_entries` - 1 sheets under it at most, in a
    /// paragraph that gives its type the attributes `given` ([`Self::para_characters`]): they lie over
    /// `[Normal Character Style]` and under the named sheets.
    fn character_style(&self, entry: Option<&Val>, max_entries: usize, mut given: &[&Val]) -> Style {
        // The entry's attributes, then the sheets it is based on.
        let mut chain: Vec<&Val> = vec![];
        let mut at = entry;
        for _ in 0..max_entries {
            let Some(style) = at else { break };
            chain.extend(style.get("6"));
            let under = sheet_index(based_on_char(style), &self.char_sheets);
            if under == Some(0) {
                chain.extend(std::mem::take(&mut given));
            }
            at = under.and_then(|i| self.char_sheets.get(i));
        }
        chain.extend(given);
        let normal = self.char_sheets.first().and_then(|s| s.get("6"));
        chain.extend(normal);
        let pick = |k: &str| chain.iter().find_map(|s| s.get(k)).or_else(|| self.defaults.get(k));
        let num = |k: &str| pick(k).and_then(Val::num);
        let on = |k: &str| !matches!(pick(k), Some(Val::Bool(false)));
        let font = num("0").and_then(|i| self.fonts.get(i as usize)).filter(|f| !f.name.is_empty());
        let size = num("1").filter(|v| *v > 0.0 && *v < 1e5).unwrap_or(12.0);
        let language =
            chain.iter().copied().chain([&self.defaults]).find_map(|style| style.get("38").and_then(Val::num).and_then(dictionary_language));
        // Key 5 of a paint names the art style that paints it ([`Self::with_paints`]).
        let styled = |k: &str| pick(k).and_then(|p| p.get("5")).and_then(Val::str).and_then(|name| self.paints.get(name)).map(Arc::clone);
        let style_name = entry
            .and_then(|r| sheet_index(based_on_char(r), &self.char_sheets))
            .and_then(|i| self.char_style_names.get(i))
            .and_then(Option::as_ref)
            .filter(|name| name.as_str() != NORMAL_CHAR_STYLE)
            .cloned();
        let stroke = if matches!(pick("57"), Some(Val::Bool(true))) { pick("54").and_then(paint) } else { None };
        let weight = |v: &Val| v.num().filter(|v| *v >= 0.0 && *v < 1e4).unwrap_or(1.0);
        // Type without a stroke has the weight that the nearest attributes over Normal's give: none
        // where they turn the stroke off, as files write 0 or Normal's 1 beside that.
        let unstroked_weight = || {
            let from_normal = |s: &Val| normal.is_some_and(|n| std::ptr::eq(n, s));
            let given = |s: &Val| if matches!(s.get("57"), Some(Val::Bool(false))) { Some(0.0) } else { s.get("63").map(weight) };
            chain.iter().copied().filter(|s| !from_normal(s)).find_map(given).unwrap_or(0.0)
        };
        let stroke_width = if stroke.is_some() { pick("63").map_or(1.0, weight) } else { unstroked_weight() };
        // The first Boolean along the chain: a value of another kind takes that of the sheet under it.
        let flag = |k: &str| chain.iter().copied().chain([&self.defaults]).find_map(|s| s.get(k).and_then(Val::flag));
        Style {
            style_name,
            font: font.map(|f| f.font().clone()),
            font_name_cut: font.is_some_and(|f| f.cut),
            size,
            leading: if on("4") { None } else { num("5").filter(|v| *v > 0.0 && *v < 1e5) },
            tracking: num("8").filter(|v| v.abs() < 1e5).unwrap_or(0.0),
            baseline_shift: num("9").filter(|v| v.abs() < 1e5).unwrap_or(0.0),
            // A turn of a whole number of revolutions more is the same turn.
            rotation: num("10").filter(|v| v.is_finite()).map_or(0.0, |v| v % 360.0),
            auto_kerning: auto_kerning(pick("11")),
            h_scale: num("6").filter(|v| *v > 0.0 && *v < 100.0).unwrap_or(1.0),
            v_scale: num("7").filter(|v| *v > 0.0 && *v < 100.0).unwrap_or(1.0),
            fill: if on("56") { Some(pick("53").and_then(paint).unwrap_or(self.default_black)) } else { None },
            // Key 59 is FillOverPrint, as listed in the public ATE keys.
            // https://github.com/Zignixx/firepixel/blob/60e3d5517df3106674b3208eb71e65471b4daec4/crates/fp-fwpng/src/ate_keys.rs#L138
            overprint_fill: flag("59").unwrap_or(false),
            stroke,
            fill_paint: styled("53"),
            stroke_paint: styled("54"),
            stroke_width,
            // Numbered as PostScript's `setlinecap` and `setlinejoin` operators number them
            // (PostScript Language Reference, 3rd ed.): in users' files the page strokes type with
            // the cap and join these give, and with key 64 as its miter limit. No file had a bevel
            // join (2). Any other value keeps the default.
            stroke_cap: match num("61") {
                Some(1.0) => LineCap::Round,
                Some(2.0) => LineCap::Square,
                _ => LineCap::Butt,
            },
            stroke_join: match num("62") {
                Some(1.0) => LineJoin::Round,
                Some(2.0) => LineJoin::Bevel,
                _ => LineJoin::Miter,
            },
            stroke_miter_limit: num("64").filter(|v| v.is_finite() && *v >= 1.0).map_or(10.0, |v| v.min(500.0)),
            overprint_stroke: flag("60").unwrap_or(false),
            caps: num("12").filter(|v| *v == 1.0 || *v == 2.0).map_or(0, |v| v as u8),
            small_caps_size: self.scripts.small_caps,
            position: match num("13") {
                Some(1.0) => CharPosition::Superscript(self.scripts.superscript),
                Some(2.0) => CharPosition::Subscript(self.scripts.subscript),
                _ => CharPosition::Normal,
            },
            tate_chu_yoko: num("35") == Some(3.0),
            standard_vertical_roman: num("35") == Some(1.0),
            language,
            aki_left: aki(pick("49")),
            aki_right: aki(pick("50")),
            underline: matches!(num("16"), Some(1.0 | 2.0)),
            strikethrough: matches!(num("15"), Some(1.0 | 2.0)),
            open_type: OpenType::read(|key| pick(key).and_then(Val::flag), num),
        }
    }
}

/// The colour of a paint of the text document: kind 0 grey (`[alpha, level]`, 1 is white), 1 RGB
/// (`[alpha, r, g, b]`), 2 CMYK (`[alpha, c, m, y, k]`). Values past those aren't read.
fn paint(p: &Val) -> Option<Color> {
    let p = p.get("0")?;
    let kind = p.get("0")?.num()? as i64;
    // Runs that take the same paint from their style each call this, so a long list would
    // otherwise be read again for each run.
    let values = |count| p.get("1")?.first_nums(count);
    let unit = |c: f64| c.clamp(0.0, 1.0) as f32;
    match kind {
        0 => {
            let [_, level]: [f64; 2] = values(2)?.try_into().ok()?;
            Some(Color::gray(1.0 - unit(level)))
        }
        1 => {
            let [_, r, g, b]: [f64; 4] = values(4)?.try_into().ok()?;
            Some(Color::rgb(unit(r), unit(g), unit(b)))
        }
        2 => {
            let [_, c, m, y, k]: [f64; 5] = values(5)?.try_into().ok()?;
            Some(Color::cmyk(unit(c), unit(m), unit(y), unit(k)))
        }
        _ => None,
    }
}

fn find_node<'a>(v: &'a Val, name: &str) -> Option<&'a Val> {
    let mut out = vec![];
    find_nodes(v, name, &mut out);
    out.into_iter().next()
}

/// The typed nodes called `name` in `v`, in order, outermost first.
fn find_nodes<'a>(v: &'a Val, name: &str, out: &mut Vec<&'a Val>) {
    match v {
        Val::Dict(d) => {
            if v.is_node(name) {
                out.push(v);
            }
            for x in d.values() {
                find_nodes(x, name, out);
            }
        }
        Val::List(l) => {
            for x in l {
                find_nodes(x, name, out);
            }
        }
        _ => {}
    }
}

/// Where the lines `found` (a frame's `L` nodes) end in the story's `text`: the characters up to
/// each one's end, and whether a hyphen that isn't in the text, or a soft hyphen of it, ends it. A line's segments (`S`, two
/// or more beside an object it wraps round) are lines of their own here, as they are in our layout.
/// A segment's key 15 has the characters it holds (key 0), line ends and the spaces a line wraps at
/// among them, and the hyphens it draws after them (key 2). Empty when a count is missing or the
/// counts don't agree with the text: each paragraph and forced line break ends a line.
fn laid_out_lines(found: &[&Val], text: &str) -> Vec<(usize, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<(usize, bool)> = vec![];
    let mut from = 0usize;
    for seg in found.iter().filter_map(|l| l.get("6")).flat_map(Val::list).filter(|c| c.is_node("S")) {
        let count = |key: &str| seg.get("15").and_then(|c| c.get(key)).and_then(Val::num);
        let Some(held) = count("0").filter(|n| *n >= 1.0 && n.fract() == 0.0) else { return vec![] };
        let end = from.saturating_add(held as usize);
        let Some(line) = chars.get(from..end) else { return vec![] };
        let Some((last, before)) = line.split_last() else { return vec![] };
        if before.iter().any(|c| matches!(c, '\r' | '\x03')) {
            return vec![];
        }
        // The letter the line ends with may have accents of its own after it.
        let letter = line.iter().rev().find(|c| !vectorcraft_text::is_mark(**c));
        let splits_word = letter.is_some_and(|c| c.is_alphabetic()) && chars.get(end).is_some_and(|c| c.is_alphabetic());
        // A soft hyphen in the text draws its hyphen where a line wraps at it.
        let soft_hyphen = *last == '\u{ad}' && chars.get(end).is_some_and(|c| !matches!(c, '\r' | '\x03'));
        out.push((end, soft_hyphen || (splits_word && count("2").is_some_and(|n| n >= 1.0))));
        from = end;
    }
    out
}

/// The start of a text document's section in an editing copy.
const TEXT_SECTION: &[u8] = b"%AI11_BeginTextDocument";
/// The end of a text document's section.
const TEXT_SECTION_END: &[u8] = b"%AI11_EndTextDocument";

/// The ASCII85 data of the text document in the editing copy `data`, its `~>` included, and all that follows it,
/// past its section too ([`ruler_origin`] finds the end). The first section with such data has the document: one with
/// only text that was never updated (`/ArtLegacyText`) can come before it. A section ends at its end marker or where
/// another one starts, and data with no `~>` in its section isn't read. Each part of `data` is searched once, however
/// many sections it has.
fn packed_document(data: &[u8]) -> Option<(&[u8], &[u8])> {
    use super::lex::find;
    const BEGIN: &[u8] = TEXT_SECTION;
    const END: &[u8] = TEXT_SECTION_END;
    const KEY: &[u8] = b"/ASCII85Decode";
    // A marker is a comment of its own: it starts its line, and its name ends there or at a `:` or a space.
    let marker = |hay: &[u8], marker: &[u8]| {
        memchr::memmem::find_iter(hay, marker).find(|at| {
            let starts = at.checked_sub(1).is_none_or(|i| matches!(hay.get(i), Some(b'\r' | b'\n')));
            starts && hay.get(at + marker.len()).is_none_or(|b| *b == b':' || b.is_ascii_whitespace())
        })
    };
    let mut rest = data;
    loop {
        let from = rest.get(marker(rest, BEGIN)? + BEGIN.len()..)?;
        let (section, later) = from.split_at_checked(marker(from, BEGIN).unwrap_or(from.len()))?;
        let section = section.get(..marker(section, END).unwrap_or(section.len()))?;
        if let Some(key) = find(section, KEY) {
            let start = key + KEY.len();
            let end = super::lex::ascii85_end(section.get(start..)?)?.end;
            // A marker's name in a string after the data ends no section, which only reading the tokens tells.
            return from.get(start..)?.split_at_checked(end);
        }
        rest = later;
    }
}

/// The canvas's centre in the units of the art, as the text document in the editing copy `data` is laid out: its
/// `x y /RulerOrigin` entry, which follows its characters, is the canvas point of the art's origin. Without a
/// readable one that puts the centre within [`MAX_AI_ART_COORD`] of the art's origin, the centre of the file's
/// template box `template`. The two agree in files saved for version 14 and later. A file saved for versions 11 to 13
/// has the template box round its artboard, and its text document stays where it was when the artboard is resized or
/// moved.
pub(super) fn type_center(data: &[u8], template: Option<[f64; 4]>) -> Option<(f64, f64)> {
    let origin = packed_document(data).and_then(|(_, rest)| ruler_origin(rest));
    let center = origin.map(|(x, y)| (CANVAS_CENTRE - x, y - CANVAS_CENTRE));
    center.filter(|(x, y)| x.abs().max(y.abs()) <= MAX_AI_ART_COORD).or_else(|| template.map(box_center))
}

/// The centre of the box `[x0, y0, x1, y1]`.
pub(super) fn box_center([x0, y0, x1, y1]: [f64; 4]) -> (f64, f64) {
    ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
}

/// Is `comment`, a comment without its first `%`, a marker that ends a text document's section: its end, or the start
/// of another?
fn ends_text_section(comment: &[u8]) -> bool {
    [TEXT_SECTION, TEXT_SECTION_END].into_iter().any(|marker| {
        let after = marker.strip_prefix(b"%").and_then(|name| comment.strip_prefix(name));
        after.is_some_and(|after| after.first().is_none_or(|b| *b == b':' || b.is_ascii_whitespace()))
    })
}

/// The `x y /RulerOrigin` entry in the text document's own dictionary. Scan what follows its characters in `rest`
/// up to the `;` that ends that dictionary, or to the comment that ends its section ([`ends_text_section`]).
fn ruler_origin(rest: &[u8]) -> Option<(f64, f64)> {
    let mut lex = Lexer::new(rest);
    let mut depth = 0usize;
    let mut array_depth = 0usize;
    let mut entry = Vec::with_capacity(3);
    let mut invalid = false;
    while let Some(t) = lex.next_token() {
        match t.tok {
            Tok::Word(b":") => {
                depth = depth.saturating_add(1);
                invalid = true;
            }
            Tok::Word(b";") if depth != 0 => depth -= 1,
            Tok::Word(b"[") if depth == 0 => {
                array_depth = array_depth.saturating_add(1);
                invalid = true;
            }
            Tok::Word(b"]") if depth == 0 && array_depth != 0 => array_depth -= 1,
            Tok::Word(b";") if array_depth != 0 => break,
            Tok::Word(b";" | b",") if depth == 0 && array_depth == 0 => {
                if !invalid && let [Tok::Num(x), Tok::Num(y), Tok::Name(b"RulerOrigin")] = entry.as_slice() {
                    return Some((*x, *y));
                }
                if matches!(t.tok, Tok::Word(b";")) {
                    break;
                }
                entry.clear();
                invalid = false;
            }
            Tok::Comment(text) if !t.hidden && ends_text_section(text) => break,
            Tok::Comment(_) => {}
            tok if !invalid && entry.len() < 3 => entry.push(tok),
            _ => invalid = true,
        }
    }
    None
}

/// How the lines of a story's layout set its characters beside each other ([`glyph_spacing`]).
#[derive(Clone, Debug, Default, PartialEq)]
struct GlyphSpacing {
    /// No glyph joins multiple letters into a ligature.
    separate: bool,
    /// The spacing adjustments after characters, in order.
    spaces: Vec<LaidSpace>,
}

/// The adjustment after a character of a layout.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LaidSpace {
    /// The character's place in the story.
    char: usize,
    adjustment: SpacingAdjustment,
}

/// The spacing the layout records, in text document units.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SpacingAdjustment {
    Fixed(f64),
    Kerning(f64),
    Unknown,
}

/// The characters, by their place among the `held` ones of segment `mapping` (its key 15), that each
/// of its `glyphs` glyphs draws, and whether one of them is a ligature. A list at key 1 has the
/// characters that aren't drawn with one glyph each, by their place (key 1): with key 0 at 1, key 2
/// characters are one glyph, and at 2 the character is key 2 glyphs (a letter and the hyphen its line
/// ends with, or a tab). None when the counts don't agree.
fn drawn_chars(mapping: &Val, held: &[char], glyphs: usize) -> Option<(Vec<usize>, bool)> {
    let whole = |v: Option<&Val>| v.and_then(Val::num).filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as usize);
    let mut others = mapping.get("1").map(Val::list).unwrap_or_default().iter().peekable();
    let (mut out, mut ligature) = (Vec::with_capacity(held.len().min(glyphs)), false);
    let mut char = 0;
    while char < held.len() {
        let other = others.next_if(|other| whole(other.get("1")) == Some(char));
        let (drawn, chars) = match other {
            None => (1, 1),
            Some(other) => match (whole(other.get("0"))?, whole(other.get("2"))?) {
                (1, chars) if chars > 0 => (1, chars),
                (2, drawn) => (drawn, 1),
                _ => return None,
            },
        };
        let end = char.checked_add(chars)?;
        let cluster = held.get(char..end)?;
        ligature |= cluster.iter().skip(1).any(|&c| !vectorcraft_text::is_mark(c));
        char = end;
        if drawn > glyphs - out.len() {
            return None;
        }
        out.extend(std::iter::repeat_n(char - 1, drawn));
    }
    (out.len() == glyphs && others.next().is_none()).then_some((out, ligature))
}

/// Append the adjustments that follow the last glyph drawn by a character.
fn strike_spaces(g: &Val, glyphs: std::ops::Range<usize>, drawn: &[usize], from: usize, out: &mut Vec<LaidSpace>) -> Option<()> {
    let adjustments = g.get("6");
    let part = |key: &str| adjustments.and_then(|a| a.get(key)).map(Val::list).unwrap_or_default();
    let (values, lengths) = (part("0"), part("1"));
    if values.len() != lengths.len() {
        return None;
    }
    let mut at = glyphs.start;
    for (adjustment, run) in values.iter().zip(lengths) {
        let run = run.num().filter(|n| *n >= 0.0 && n.fract() == 0.0)? as usize;
        let next = at.checked_add(run).filter(|&end| end <= glyphs.end)?;
        if let Some(adjustment) = spacing_adjustment(adjustment) {
            let last = |i: &usize| drawn.get(*i) != drawn.get(*i + 1);
            let after = (at..next).filter(last).filter_map(|i| drawn.get(i));
            out.extend(after.map(|char| LaidSpace { char: from + char, adjustment }));
        }
        at = next;
    }
    Some(())
}

fn spacing_adjustment(adjustment: &Val) -> Option<SpacingAdjustment> {
    let space = |key: &str| adjustment.get(key).and_then(Val::num);
    if let Some(kerning) = space("7") {
        return Some(SpacingAdjustment::Kerning(kerning));
    }
    if adjustment.get("4").is_some() {
        return None;
    }
    if matches!(adjustment.get("6"), Some(Val::Bool(true))) {
        return Some(SpacingAdjustment::Unknown);
    }
    space("3").map(SpacingAdjustment::Fixed)
}

/// The spacing that the lines `found` (a frame's `L` nodes) set the story's `text` with.
/// Each glyph strike (`G`) of a segment (`S`) lists its glyphs at key 5, or, in later versions, at
/// key 0 of key 21, and what moves the next glyph at key 6: runs of glyphs (key 1) of one adjustment
/// each (key 0). Its key 3 is a fixed space, and key 7 the share of it that is kerning, in later
/// versions. A set width (key 4, a tab) isn't kerning, and a key 3 with automatic tightening in it
/// (key 6) doesn't tell the kerning. None when the lines don't hold the whole story or their counts
/// don't agree.
fn glyph_spacing(found: &[&Val], text: &str) -> Option<GlyphSpacing> {
    let mut out = GlyphSpacing { separate: true, spaces: vec![] };
    let chars: Vec<_> = text.chars().collect();
    let mut from = 0usize;
    for line in found.iter().filter_map(|line| line.get("6")) {
        for seg in line.list().iter().filter(|c| c.is_node("S")) {
            let mapping = seg.get("15")?;
            let held = mapping.get("0").and_then(Val::num).filter(|n| *n >= 1.0 && n.fract() == 0.0)? as usize;
            let end = from.checked_add(held)?;
            let segment = chars.get(from..end)?;
            let strikes = || seg.get("6").map(Val::list).unwrap_or_default().iter().filter(|c| c.is_node("G"));
            let glyphs = |g: &Val| {
                let listed = g.get("5").map_or(0, |l| l.list().len());
                if listed > 0 { listed } else { g.get("21").and_then(|d| d.get("0")).map_or(0, |l| l.list().len()) }
            };
            let (drawn, ligature) = drawn_chars(mapping, segment, strikes().map(glyphs).sum())?;
            out.separate &= !ligature;
            let mut first = 0;
            for g in strikes() {
                let end = first + glyphs(g);
                strike_spaces(g, first..end, &drawn, from, &mut out.spaces)?;
                first = end;
            }
            from = end;
            if from < chars.len() {
                end_segment_space(&mut out.spaces, from - 1);
            }
        }
    }
    (from == chars.len() && from > 0).then_some(out)
}

/// Make the kerning after `char`, the last character of a segment, unknown unless the layout gives
/// it by itself. The next glyph is on another line, or past an object the line wraps round, so there
/// is none to kern against. Only key 7 tells the kerning from other spacing the end carries.
fn end_segment_space(spaces: &mut Vec<LaidSpace>, char: usize) {
    let unknown = LaidSpace { char, adjustment: SpacingAdjustment::Unknown };
    match spaces.last_mut().filter(|space| space.char == char) {
        Some(LaidSpace { adjustment: SpacingAdjustment::Kerning(_), .. }) => {}
        Some(last) => *last = unknown,
        None => spaces.push(unknown),
    }
}

/// Letters that fonts commonly join by default, each with the one before it. Type without any keeps
/// no note that its file draws them apart: a font's OpenType ligatures form in the file too, and
/// only those of a font's other tables, or of a substitute font, could differ.
const LIGATURE_PAIRS: [&str; 12] = ["ff", "fi", "fl", "fj", "fb", "fh", "fk", "ft", "Th", "ct", "st", "sp"];

/// A point of the canvas (y down) in the units of the art (y up), given the canvas's centre
/// `template` there ([`type_center`]).
fn to_art((x, y): (f64, f64), template: (f64, f64)) -> (f64, f64) {
    (x - CANVAS_CENTRE + template.0, CANVAS_CENTRE + template.1 - y)
}

/// Closer than this (points of the document) to where the file has it, and a line stays where it is.
const SAME_LINE: f64 = 0.5;

/// Where the baseline of `line` goes in the layout's line space for the file's line at `at`, a point
/// of the type's own space. Vertical type's line space is a quarter turn from the document (a line's
/// height is how far left of the frame's right edge its column is), and the file's line is the
/// column's centre line, the middle of the line (as `TextLayout::baselines` has it): the baseline is
/// that far from it.
fn baseline_at(vertical: bool, at: Point, line: &vectorcraft_text::LineInfo) -> f64 {
    if vertical { -at.x - (line.descent - line.ascent) / 2.0 } else { at.y }
}

/// Does a line that the file starts at `at` start in the row or column `cell`, which `line` is laid out
/// in? A negative indent starts a line before its cell. Where another of the cells `beside` each other
/// along the lines has that place too, as between columns without a gutter, the line is in the one in
/// which `line` would start nearer to it.
fn starts_in_cell(vertical: bool, at: Point, line: &vectorcraft_text::LineInfo, cell: Rect, beside: &[Rect]) -> bool {
    let along = |r: Rect| if vertical { (r.y0, r.y1) } else { (r.x0, r.x1) };
    let edge = |r: Rect| if line.para_rtl { along(r).1 } else { along(r).0 };
    let start = if line.para_rtl { line.x1 } else { line.x0 };
    let (place, height, (top, bottom)) = if vertical { (at.y, at.x, (cell.x0, cell.x1)) } else { (at.x, at.y, (cell.y0, cell.y1)) };
    // How far from the place the line would start in the cell `r`, when that has the place.
    let away = |r: Rect| {
        let ((from, to), start) = (along(r), edge(r) + start - edge(cell));
        (from.min(start) - SAME_LINE..=to.max(start) + SAME_LINE).contains(&place).then_some((place - start).abs())
    };
    (top - SAME_LINE..=bottom + SAME_LINE).contains(&height)
        && away(cell).is_some_and(|own| beside.iter().filter_map(|r| away(*r)).all(|other| own <= other + SAME_LINE))
}

/// How far below the top of its cell the first line of the area type `probe`, laid out as `first`, has
/// its baseline when that is at `want` in the layout's line space.
fn hung_baseline(mut probe: TextObject, first: &vectorcraft_text::LineInfo, want: f64) -> f64 {
    // A shaped frame can drop the line below its first baseline to where it has room, so the two
    // differ by more than the file's line moves: the file's distance from the inset-adjusted top is
    // taken when the line goes there with it.
    if !probe.vertical
        && let TextKind::Area { frame } = &probe.kind
        && let Some(top) = frame.bounds().map(|b| b.y0 + probe.area.inset.max(0.0))
        && (first.baseline - top - first.first_baseline).abs() > 1e-6
        && want - top > 0.0
    {
        (probe.area.first_baseline, probe.area.first_baseline_min) = (vectorcraft_doc::FirstBaseline::Fixed, want - top);
        let tried = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
        if tried.lines.first().is_some_and(|l| l.region == 0 && (l.baseline - want).abs() <= SAME_LINE) {
            return want - top;
        }
    }
    first.first_baseline + (want - first.baseline)
}

/// Segments of the canvas as a path of the document.
fn path_of(segments: &[[f64; 8]], template: (f64, f64), to_doc: Affine) -> PathData {
    let at = |x: f64, y: f64| {
        let (x, y) = to_art((x, y), template);
        to_doc * Point::new(x, y)
    };
    let mut bp = BezPath::new();
    for (i, [x0, y0, x1, y1, x2, y2, x3, y3]) in segments.iter().enumerate() {
        if i == 0 {
            bp.move_to(at(*x0, *y0));
        }
        bp.curve_to(at(*x1, *y1), at(*x2, *y2), at(*x3, *y3));
    }
    let closed = closed(segments);
    if closed {
        bp.close_path();
    }
    PathData::from_bezpath(&bp)
}

/// Do `segments` end where they start (a closed path)?
fn closed(segments: &[[f64; 8]]) -> bool {
    matches!((segments.first(), segments.last()), (Some(f), Some(l)) if (f[0] - l[6]).abs() < 1e-3 && (f[1] - l[7]).abs() < 1e-3)
}

/// Where on `segments` the place `t` (segment index and the place in it) is, as a fraction of their
/// length. Each segment is measured where it lies in the document, as [`path_of`] carries it there
/// with `template` and `to_doc`, by [`arc_length`]: as the text engine measures the path to place
/// the type, and as [`turn_under`] measures it.
pub fn length_fraction(segments: &[[f64; 8]], t: f64, template: (f64, f64), to_doc: Affine) -> f64 {
    let at = |x: f64, y: f64| {
        let (x, y) = to_art((x, y), template);
        to_doc * Point::new(x, y)
    };
    let cubic = |s: &[f64; 8]| CubicBez::new(at(s[0], s[1]), at(s[2], s[3]), at(s[4], s[5]), at(s[6], s[7]));
    let lengths: Vec<f64> = segments.iter().map(|s| arc_length(PathSeg::Cubic(cubic(s)))).collect();
    // `path_of` closes a frame whose endpoints agree within the source tolerance.
    // After scaling, the closing edge can have a measurable length.
    let closing = if closed(segments) {
        segments
            .first()
            .zip(segments.last())
            .map_or(0.0, |(first, last)| arc_length(PathSeg::Line(Line::new(at(last[6], last[7]), at(first[0], first[1])))))
    } else {
        0.0
    };
    let total: f64 = lengths.iter().sum::<f64>() + closing;
    if !total.is_finite() || total <= 1e-9 {
        return 0.0;
    }
    let whole = t.floor().max(0.0) as usize;
    let before: f64 = lengths.iter().take(whole).sum();
    // The part of the segment `t` is on, held to the segment's whole length: a segment too far out
    // to measure has none, though a part near its start may lie close enough in to measure, and a
    // part measured on its own may come out a little longer than the whole. So the fraction never
    // passes the next segment's start.
    let within = match (segments.get(whole), lengths.get(whole)) {
        (Some(s), Some(&of)) if of > 0.0 => arc_length(PathSeg::Cubic(cubic(s).subsegment(0.0..t.fract().clamp(0.0, 1.0)))).min(of),
        _ => 0.0,
    };
    ((before + within) / total).clamp(0.0, 1.0)
}

/// The spacing (Type on a Path Options › Spacing) that the layout `f` of type on a path implies.
/// The file closes its glyphs up round the outside of a curve and opens them up round the inside,
/// even where its frame keeps no spacing; the text engine spaces glyphs that way by the spacing
/// (`vectorcraft_text`'s `path_steps`): between two glyphs' centres, the path's length `s`, their
/// advances' mean `a` and how far it turns `t` (away from their tops) make `s + t × spacing = a`.
/// Fitted over every pair of the layout's glyphs; none where the path doesn't turn under them.
/// The length `s` is on the path: Align to Path moves the baselines off it, by the distance `G`
/// keeps. Under 3D Ribbon the glyphs' baselines stay level, so their feet show how the path turns.
fn path_spacing(f: &Val, effect: PathEffect) -> f64 {
    let mut found = vec![];
    find_nodes(f, "G", &mut found);
    let (mut sum, mut turns) = (0.0, 0.0);
    for g in found {
        // How far the baseline lies from the path, towards the glyphs' feet. Only Rainbow's and 3D
        // Ribbon's feet are square to the path; Skew's are upright, so its alignment moves every
        // baseline the same way and leaves the distances between them.
        let offset = if matches!(effect, PathEffect::Rainbow | PathEffect::Ribbon3d) {
            g.get("0").and_then(|o| o.get("0")).and_then(|o| o.first_nums(2)).and_then(|o| o.get(1).copied()).filter(|o| o.is_finite()).unwrap_or(0.0)
        } else {
            0.0
        };
        // Each glyph's origin, its matrix (along its baseline, then towards its foot) and where it
        // ends along the line; the lists end with where the line ends.
        let Some(at) = g.get("21") else { continue };
        let list = |k: &str| at.get(k).and_then(Val::nums).unwrap_or_default();
        let (xs, ys, ends) = (list("1"), list("2"), list("4"));
        if effect == PathEffect::StairStep {
            let (s, t) = stair_step_fit(&xs, &ys, &ends);
            sum += s;
            turns += t;
            continue;
        }
        let matrices = list("3");
        let glyphs: Vec<(Point, f64, kurbo::Vec2, kurbo::Vec2)> = xs
            .iter()
            .zip(&ys)
            .zip(matrices.as_chunks::<6>().0)
            .zip(ends.windows(2))
            .map(|(((x, y), [a, b, c, d, ..]), e)| {
                let advance = e.get(1).zip(e.first()).map_or(0.0, |(e1, e0)| e1 - e0);
                let along = kurbo::Vec2::new(*a, *b);
                (Point::new(*x, *y) + along * (advance * 0.5), advance, along, kurbo::Vec2::new(*c, *d))
            })
            .collect();
        for w in glyphs.windows(2) {
            let [(p, a0, along, foot), (q, a1, next, next_foot)] = w else { continue };
            // 3D Ribbon's level baseline faces the way the path runs, so where the path runs left its
            // baseline and foot are turned round: `side` turns them back.
            let side = |baseline: &kurbo::Vec2| if effect == PathEffect::Ribbon3d && baseline.x < 0.0 { -1.0 } else { 1.0 };
            let (side, next_side) = (side(along), side(next));
            let (along, next) = if effect == PathEffect::Ribbon3d {
                (kurbo::Vec2::new(foot.y, -foot.x) * side, kurbo::Vec2::new(next_foot.y, -next_foot.x) * next_side)
            } else {
                (*along, *next)
            };
            // The turn is measured against a foot square to the path: Rainbow's and 3D Ribbon's own,
            // else the baseline turned a right angle, as theirs is (Skew's feet stay upright).
            let square =
                if matches!(effect, PathEffect::Rainbow | PathEffect::Ribbon3d) { *foot * side } else { kurbo::Vec2::new(-along.y, along.x) };
            let turn = next.dot(square).atan2(next.dot(along));
            // The length of the arc between the centres (the path is taken to be round there). A
            // corner (a turn of more than a radian between two glyphs) isn't round: left out. So is a
            // 3D Ribbon pair either side of where the path turns back, when an alignment puts their
            // baselines on opposite sides of the path.
            let half = turn.abs() * 0.5;
            let chord = (*q - *p).hypot();
            let length = if half > 1e-9 { chord * half / half.sin() } else { chord } + turn * offset * side;
            let apart = side != next_side && offset != 0.0;
            if !apart && turn.abs() <= 1.0 && length.is_finite() && a0.is_finite() && a1.is_finite() {
                sum += ((a0 + a1) * 0.5 - length) * turn;
                turns += turn * turn;
            }
        }
    }
    let spacing = sum / turns;
    if turns > 1e-6 && spacing.is_finite() { spacing.clamp(-1000.0, 1000.0) } else { 0.0 }
}

/// Does layout `f` keep its glyphs' positions (key 21 of a line's glyph run), which
/// [`path_spacing`] measures the spacing from? Some files keep only the glyphs and their tracking.
fn has_glyph_positions(f: &Val, effect: PathEffect) -> bool {
    let mut found = vec![];
    find_nodes(f, "G", &mut found);
    found.iter().any(|g| {
        let Some(at) = g.get("21") else { return false };
        let readable =
            |key, count| at.get(key).is_some_and(|v| v.list().len() >= count && v.list().iter().all(|n| n.num().is_some_and(f64::is_finite)));
        // Stair Step uses the origins and advances without baseline matrices.
        readable("1", 1) && readable("2", 1) && readable("4", 2) && (effect == PathEffect::StairStep || readable("3", 6))
    })
}

/// The most points [`turn_under`] retains, counted as the path is flattened. Type on a
/// path in the files read so far runs along a few curves, which flatten within
/// [`TURN_TOLERANCE`] into a few hundred points (a circle 10,000 pt across takes about 530), so
/// 16,384 leaves room for paths far longer and more detailed than those, while a path made to
/// flatten into millions of points (a huge number of segments, or a curve whose points lie very far
/// apart) retains no more points than this. Each segment's length is measured as the text engine
/// measures it to lay the type out, with one extra pass to locate brackets in a coarse outline.
const MAX_TURN_POINTS: usize = 16_384;

/// How far [`turn_under`]'s flattened outline of a path may stray from it, in points.
const TURN_TOLERANCE: f64 = 0.1;

/// How closely [`arc_length`] measures a segment, in document points: as the text engine measures
/// the path it places type on (`craft_geom::ArcPath`).
const ARC_ACCURACY: f64 = 1e-4;

/// The points [`turn_under`] measures a path on, each with its distance along the
/// path: the length of the segments before it, as the text engine measures them
/// ([`segment_length`]), and its share of its own segment's length. The brackets are placed by
/// those lengths, so a corner between segments lies where a bracket put on it does, however much
/// shorter the flattened segments run.
#[derive(Default)]
struct Outline {
    points: Vec<Point>,
    /// The chord into each point, computed from the source curve's derivative rather
    /// than by subtracting two interpolated coordinates far from the origin.
    directions: Vec<kurbo::Vec2>,
    along: Vec<f64>,
    /// Indices of the first retained point in each subpath, with no step across the move.
    breaks: Vec<usize>,
    /// Curves retained in the detailed outline and segments at coarse brackets, for actual tangents.
    curves: Vec<CurveMeasure>,
    /// The turn accumulated before thinning the coarse control polygon.
    coarse_turn: Option<f64>,
    closed: bool,
}

struct CurveMeasure {
    segment: PathSeg,
    start: f64,
    length: f64,
    first: usize,
    end: usize,
}

impl Outline {
    fn push_coarse_point(&mut self, p: Point, at: f64, at_break: &mut bool) {
        let direction = if *at_break { kurbo::Vec2::ZERO } else { self.points.last().map_or(kurbo::Vec2::ZERO, |q| p - *q) };
        if *at_break {
            self.breaks.push(self.points.len());
            *at_break = false;
        }
        self.points.push(p);
        self.directions.push(direction);
        self.along.push(at);
    }

    /// Gives the points from `first` on, made along a segment that is `length` long and
    /// starts `start` along the path, their distances: the segment's length shared out by the
    /// lengths of the steps between them, so the last is at its end.
    fn spread(&mut self, first: usize, start: f64, length: f64) {
        let made = self.directions.get(first..).unwrap_or_default();
        let mut walked = Vec::with_capacity(made.len());
        let mut sum = 0.0;
        for d in made {
            sum += d.hypot();
            walked.push(sum);
        }
        let n = walked.len() as f64;
        for (k, w) in walked.iter().enumerate() {
            let share = if sum > 0.0 && sum.is_finite() { w / sum } else { (k + 1) as f64 / n };
            self.along.push(start + length * share);
        }
    }
}

/// How long the segment `el` from `from` is ([`arc_length`]); 0 for a move or a close.
fn segment_length(from: Point, el: &PathEl) -> f64 {
    match *el {
        PathEl::LineTo(p) => arc_length(PathSeg::Line(Line::new(from, p))),
        PathEl::QuadTo(c, p) => arc_length(PathSeg::Quad(QuadBez::new(from, c, p))),
        PathEl::CurveTo(a, b, p) => arc_length(PathSeg::Cubic(CubicBez::new(from, a, b, p))),
        PathEl::MoveTo(_) | PathEl::ClosePath => 0.0,
    }
}

/// How long `seg` is, as the text engine measures it (`craft_geom::path::measured_arclen`, which
/// gives 0 for a segment too far out to measure, before integrating), to [`ARC_ACCURACY`] or a
/// billionth of its control polygon's length, whichever is looser: a huge segment then takes no
/// more work to measure than a small one. The brackets of type on a path ([`length_fraction`]) and
/// [`turn_under`]'s outline are both measured by it, so a bracket on an anchor and the outline's
/// corner there agree to that accuracy.
fn arc_length(seg: PathSeg) -> f64 {
    let polygon: f64 = match seg {
        PathSeg::Line(l) => (l.p1 - l.p0).hypot(),
        PathSeg::Quad(q) => (q.p1 - q.p0).hypot() + (q.p2 - q.p1).hypot(),
        PathSeg::Cubic(c) => (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot(),
    };
    measured_arclen(&seg, ARC_ACCURACY.max(polygon * 1e-9))
}

/// `path` as an [`Outline`] for [`turn_under`]: each curve in even steps of its parameter,
/// as many as keep within [`TURN_TOLERANCE`] of it ([`curve_steps`]), counted against what is
/// left of [`MAX_TURN_POINTS`] before any is made. Each later element keeps one point of that,
/// including moves and closes. A path with more elements than fit is outlined by its control
/// polygon, thinned to fit while retaining the bracket segments ([`control_polygon`]). Distances run across all subpaths as they do
/// in `ArcPath`, with no segment across a move. Empty where a curve's points aren't numbers.
fn turn_outline(path: &BezPath, brackets: [f64; 2]) -> Outline {
    let elements = path.elements();
    let moves = elements.iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count();
    let closes = elements.iter().filter(|el| matches!(el, PathEl::ClosePath)).count();
    let implicit_close = moves == 1
        && elements.len() > 1
        && elements
            .first()
            .and_then(|el| el.end_point())
            .zip(elements.last().and_then(|el| el.end_point()))
            .is_some_and(|(a, b)| (a - b).hypot() <= 1e-9);
    let closed = (moves > 0 && moves == closes) || implicit_close;
    if elements.len() > MAX_TURN_POINTS {
        let length: f64 = path.segments().map(arc_length).sum();
        return Outline { closed, ..control_polygon(elements, brackets, length, closed) };
    }
    let mut out = Outline { closed, ..Outline::default() };
    let mut start = 0.0;
    let mut subpath_start = Point::ZERO;
    for (i, el) in elements.iter().enumerate() {
        if let PathEl::MoveTo(p) = *el {
            subpath_start = p;
            out.breaks.push(out.points.len());
            out.points.push(p);
            out.directions.push(kurbo::Vec2::ZERO);
            out.along.push(start);
            continue;
        }
        let Some(from) = out.points.last().copied() else { continue };
        // The close is its own segment, with a point at the start of this subpath.
        let el = if matches!(el, PathEl::ClosePath) { PathEl::LineTo(subpath_start) } else { *el };
        let remaining = elements.len().saturating_sub(i + 1);
        let room = MAX_TURN_POINTS.saturating_sub(out.points.len() + remaining);
        let Some(steps) = curve_steps(from, &el, room) else { return Outline { closed, ..Outline::default() } };
        let first = out.points.len();
        let at = |i: usize| i as f64 / steps as f64;
        match el {
            PathEl::LineTo(p) => {
                out.points.push(p);
                out.directions.push(p - from);
            }
            PathEl::QuadTo(c, p) => {
                let q = QuadBez::new(from, c, p);
                out.points.extend((1..=steps).map(|i| q.eval(at(i))));
                let d = q.deriv();
                out.directions.extend((1..=steps).map(|i| {
                    let (a, b) = (at(i - 1), at(i));
                    d.eval((a + b) * 0.5).to_vec2() * (b - a)
                }));
            }
            PathEl::CurveTo(a, b, p) => {
                let c = CubicBez::new(from, a, b, p);
                out.points.extend((1..=steps).map(|i| c.eval(at(i))));
                let d = c.deriv();
                // The cubic's quadratic derivative integrates exactly with Simpson's rule.
                out.directions.extend((1..=steps).map(|i| {
                    let (a, b) = (at(i - 1), at(i));
                    (d.eval(a).to_vec2() + 4.0 * d.eval((a + b) * 0.5).to_vec2() + d.eval(b).to_vec2()) * ((b - a) / 6.0)
                }));
            }
            PathEl::MoveTo(_) | PathEl::ClosePath => {}
        }
        let length = segment_length(from, &el);
        out.spread(first, start, length);
        let segment = match el {
            PathEl::QuadTo(c, p) => Some(PathSeg::Quad(QuadBez::new(from, c, p))),
            PathEl::CurveTo(a, b, p) => Some(PathSeg::Cubic(CubicBez::new(from, a, b, p))),
            _ => None,
        };
        if let Some(segment) = segment
            && length.is_finite()
            && length > 0.0
        {
            out.curves.push(CurveMeasure { segment, start, length, first: first - 1, end: out.points.len() - 1 });
        }
        start += length;
    }
    out
}

/// How many even steps of its parameter the segment `el` from `from` takes to keep within
/// [`TURN_TOLERANCE`], found from its points without making any: a step strays from a curve by at
/// most an eighth of the step squared times the largest length of the curve's second derivative.
/// At least 1 and at most `room` (fewer steps than it needs where it needs more). `None` where the
/// curve's points aren't numbers, so it can't be measured.
fn curve_steps(from: Point, el: &PathEl, room: usize) -> Option<usize> {
    let bend = match *el {
        PathEl::LineTo(_) => return Some(1),
        PathEl::MoveTo(_) | PathEl::ClosePath => return Some(0),
        // The second derivative is 2 (p0 - 2 p1 + p2) throughout.
        PathEl::QuadTo(c, p) => 2.0 * ((p - c) - (c - from)).hypot(),
        // It runs straight from 6 (p0 - 2 p1 + p2) to 6 (p1 - 2 p2 + p3).
        PathEl::CurveTo(a, b, p) => {
            let middle = b - a;
            6.0 * (middle - (a - from)).hypot().max(((p - b) - middle).hypot())
        }
    };
    // `f64::max` passes over a NaN, so a point that isn't a number is checked here. A curve so
    // large that its bend is infinite needs more steps than any room and takes all of it.
    if bend.is_nan() {
        return None;
    }
    // Even a shallow curve needs an interior sample to measure its turn. Keep the one
    // reserved point when there is no room for another.
    let minimum = if bend > 0.0 { 2.0 } else { 1.0 };
    let steps = (bend / (8.0 * TURN_TOLERANCE)).sqrt().ceil().max(minimum);
    // Compared as floats, so steps too many for a `usize` don't fit.
    Some(if steps < room as f64 { steps as usize } else { room.max(1) })
}

/// The control polygon of a path's `elements` (each segment's control points and its end, in
/// order), for a path with more elements than [`MAX_TURN_POINTS`]: every so many of its points,
/// few enough to fit, and its last, each with its distance along the path (its segment's length
/// shared out along the segment's control polygon). Thinned out like this it is a coarser outline of
/// the path, as a polygon through every so many of a long path's points is. A curve's control
/// polygon leaves and reaches it along its tangents, so where the curve bends one way the polygon
/// turns as far, to the same side.
fn control_polygon(elements: &[PathEl], brackets: [f64; 2], length: f64, closed: bool) -> Outline {
    let points_of = |el: &PathEl| match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => [Some(p), None, None],
        PathEl::QuadTo(c, p) => [Some(c), Some(p), None],
        PathEl::CurveTo(a, b, p) => [Some(a), Some(b), Some(p)],
        PathEl::ClosePath => [None; 3],
    };
    let count = elements.iter().flat_map(points_of).flatten().count() + elements.iter().filter(|el| matches!(el, PathEl::ClosePath)).count();
    // Reserve up to four points for each bracket segment; thin the remaining polygon.
    let every = count.div_ceil(MAX_TURN_POINTS - 9).max(1);
    let span = TurnSpan::new(brackets, length, closed);
    let near = span.near;
    let whole = span.whole;
    let mut turns = TurnSum::new(span);
    let distance = |fraction: f64| if closed { (fraction * length).rem_euclid(length) } else { fraction * length };
    let [from, to] = brackets.map(distance);
    let from = if closed && from >= length - near { 0.0 } else { from };
    let to = if closed && to <= near { length } else { to };
    let retain = |start: f64, end: f64| !whole && ((from >= start - near && from < end - near) || (to > start + near && to <= end + near));
    let mut out = Outline::default();
    let (mut index, mut start, mut from) = (0usize, 0.0, None::<Point>);
    let mut subpath_start = Point::ZERO;
    let mut at_break = false;
    for el in elements {
        if let PathEl::MoveTo(p) = *el {
            subpath_start = p;
            from = Some(p);
            at_break = true;
        }
        let el = if matches!(el, PathEl::ClosePath) { PathEl::LineTo(subpath_start) } else { *el };
        let corners = points_of(&el);
        let length = from.map_or(0.0, |f| segment_length(f, &el));
        let mut prev = from.unwrap_or_default();
        let curve = match el {
            PathEl::LineTo(p) => Some(PathSeg::Line(Line::new(prev, p))),
            PathEl::QuadTo(c, p) => Some(PathSeg::Quad(QuadBez::new(prev, c, p))),
            PathEl::CurveTo(a, b, p) => Some(PathSeg::Cubic(CubicBez::new(prev, a, b, p))),
            _ => None,
        }
        .filter(|_| out.curves.len() < 2 && length > 0.0 && length.is_finite() && retain(start, start + length));
        let first = if curve.is_some() {
            if at_break || out.points.last() != Some(&prev) || out.along.last() != Some(&start) {
                out.push_coarse_point(prev, start, &mut at_break);
            }
            out.points.len().saturating_sub(1)
        } else {
            0
        };
        let polygon: f64 = corners.iter().flatten().fold((0.0, prev), |(sum, q), p| (sum + (*p - q).hypot(), *p)).0;
        let mut walked = 0.0;
        let share = |walked: f64| if polygon > 0.0 && polygon.is_finite() { walked / polygon } else { 1.0 };
        for p in corners.into_iter().flatten() {
            let direction = p - prev;
            // Count each control-polygon turn before thinning, so skipped internal loops
            // cannot disappear even when the brackets' actual segments are retained.
            turns.push(direction, start + length * share(walked));
            walked += direction.hypot();
            prev = p;
            if curve.is_some() || index % every == 0 || index + 1 == count {
                out.push_coarse_point(p, start + length * share(walked), &mut at_break);
            }
            index += 1;
        }
        if let Some(segment) = curve {
            out.curves.push(CurveMeasure { segment, start, length, first, end: out.points.len() - 1 });
        }
        start += length;
        from = el.end_point().or(from);
    }
    out.coarse_turn = Some(turns.finish());
    out
}

/// The most a stretch of path turns ([`turn_under`]) and is still straight, where spacing changes
/// nothing: less than a tenth of a degree.
pub const STRAIGHT_TURN: f64 = 1e-3;

/// How far `path` turns between `from` and `to` (fractions of its length, `to` up to 2 round a
/// closed path, as [`TextKind::path_span`] gives them), in radians: positive where it turns from x
/// towards y, as the text engine measures a turn away from the glyphs' tops. The complete path
/// has the same distance order as `ArcPath`, and successive real segments supply the directions
/// across a compound path's seam.
pub fn turn_under(path: &BezPath, from: f64, to: f64) -> f64 {
    let outline = turn_outline(path, [from, to]);
    let Outline { directions, along, breaks, closed, .. } = &outline;
    let closed = *closed;
    let length = along.last().copied().unwrap_or(0.0);
    if !(length.is_finite() && length > 1e-9) {
        return 0.0;
    }
    let span = TurnSpan::new([from, to], length, closed);
    let TurnSpan { from, to, near, whole, .. } = span;
    // Detailed chords are computed from derivatives, and coarse turns are accumulated
    // before thinning. Neither needs a second allocation or a wraparound point list.
    let mut total = outline.coarse_turn.unwrap_or_else(|| {
        let mut turns = TurnSum::new(span);
        for (index, (direction, at)) in directions.iter().skip(1).zip(along).enumerate() {
            if breaks.binary_search(&(index + 1)).is_err() {
                turns.push(*direction, *at);
            }
        }
        turns.finish()
    });
    if !whole {
        // Chord joins wholly inside the span approximate the turn, but its two clipped
        // ends can lie inside a curve, even in a single chord. Correct the direction at
        // each such bracket with that curve's actual tangent. The chord on the inside of
        // the bracket is the one used by the sum above, including its corner tolerance.
        let inside_start = (from + near).min((from + to) * 0.5);
        let inside_end = (to - near).max((from + to) * 0.5);
        let on_path = |at: f64| if closed { at.rem_euclid(length) } else { at };
        let start_at = on_path(from);
        let start_at = if closed && start_at >= length - near { 0.0 } else { start_at };
        let end_at = on_path(to);
        let end_at = if closed && end_at <= near { length } else { end_at };
        if let Some((tangent, chord)) = boundary_directions(&outline, start_at, on_path(inside_start), true, true, near) {
            total += tangent.cross(chord).atan2(tangent.dot(chord));
        }
        if let Some((tangent, chord)) = boundary_directions(&outline, end_at, on_path(inside_end), false, inside_start == inside_end, near) {
            total += chord.cross(tangent).atan2(chord.dot(tangent));
        }
    }
    if total.is_finite() { total } else { 0.0 }
}

/// The brackets in the same cumulative distances used to measure the chords.
#[derive(Clone, Copy)]
struct TurnSpan {
    from: f64,
    to: f64,
    length: f64,
    near: f64,
    closed: bool,
    whole: bool,
}

impl TurnSpan {
    fn new([from, to]: [f64; 2], length: f64, closed: bool) -> Self {
        // Only a full lap counts a corner at its start. A nearly complete lap is
        // still partial, even if the gap is within the corner-matching tolerance.
        let whole = closed && to >= from + 1.0;
        let (from, to) = (from * length, to * length);
        // The brackets and corners use the same segment lengths. Match their
        // local measurement and cumulative-distance rounding, independent of
        // the approximation tolerance of a remote long segment.
        let near = (2.0 * ARC_ACCURACY + length * f64::EPSILON * 8.0).min((to - from).max(0.0) * 0.25);
        Self { from, to, length, near, closed, whole }
    }

    fn includes(self, at: f64) -> bool {
        let inside = |at| (at > self.from + self.near || (self.whole && at >= self.from - self.near)) && at < self.to - self.near;
        inside(at) || (self.closed && inside(at + self.length))
    }
}

/// Sum chord turns in path order, retaining only the first and previous
/// directions. Moving between subpaths supplies no artificial connecting chord.
struct TurnSum {
    span: TurnSpan,
    first: Option<(kurbo::Vec2, f64)>,
    previous: Option<kurbo::Vec2>,
    total: f64,
}

impl TurnSum {
    fn new(span: TurnSpan) -> Self {
        Self { span, first: None, previous: None, total: 0.0 }
    }

    fn push(&mut self, direction: kurbo::Vec2, at: f64) {
        if !has_turn_direction(direction) {
            return;
        }
        if let Some(previous) = self.previous {
            if self.span.includes(at) {
                self.total += previous.cross(direction).atan2(previous.dot(direction));
            }
        } else {
            self.first = Some((direction, at));
        }
        self.previous = Some(direction);
    }

    fn finish(mut self) -> f64 {
        if self.span.closed
            && let (Some((first, at)), Some(last)) = (self.first, self.previous)
            && self.span.includes(at)
        {
            self.total += last.cross(first).atan2(last.dot(first));
        }
        self.total
    }
}

/// Stationary steps cannot supply a direction. The cutoff is independent of path extent.
fn has_turn_direction(d: kurbo::Vec2) -> bool {
    let length = d.hypot();
    length > 1e-9 && length.is_finite()
}

/// The real tangent at a bracket clipped inside a curve, and the sampled chord just inside it.
/// At a segment boundary, use the curve tangent on the inside of the span. This excludes
/// the corner across the boundary while retaining the turn of the curve itself.
fn boundary_directions(outline: &Outline, at: f64, inside: f64, start: bool, after: bool, near: f64) -> Option<(kurbo::Vec2, kurbo::Vec2)> {
    let curve = outline.curves.iter().find(|c| {
        let end = c.start + c.length;
        if start { at >= c.start - near && at < end - near } else { at > c.start + near && at <= end + near }
    })?;
    let distances = &outline.along[curve.first..=curve.end];
    let offset = distances.partition_point(|&d| if after { d <= inside } else { d < inside }).saturating_sub(1).min(distances.len() - 2);
    let index = curve.first + offset;
    let chord = outline.directions[index + 1];
    let chord = if has_turn_direction(chord) {
        chord
    } else if start {
        outline.directions[index + 1..=curve.end].iter().copied().find(|d| has_turn_direction(*d))?
    } else {
        outline.directions[curve.first + 1..=index + 1].iter().rev().copied().find(|d| has_turn_direction(*d))?
    };
    let offset = (at - curve.start).clamp(0.0, curve.length);
    let t = if offset <= near {
        0.0
    } else if curve.length - offset <= near {
        1.0
    } else {
        curve.segment.inv_arclen(offset, ARC_ACCURACY.max(curve.length * 1e-9))
    };
    let tangent = curve_tangent(curve.segment, t)?;
    Some((tangent, chord))
}

/// A regular derivative gives the tangent. A collapsed end handle still has an
/// inward one-sided tangent, found from the first distinct control point.
fn curve_tangent(segment: PathSeg, t: f64) -> Option<kurbo::Vec2> {
    let unit = |d: kurbo::Vec2| {
        let length = d.hypot();
        (length.is_finite() && length > 0.0).then(|| d / length)
    };
    let candidates = match segment {
        PathSeg::Quad(q) if t == 0.0 => [q.p1 - q.p0, q.p2 - q.p0, kurbo::Vec2::ZERO],
        PathSeg::Quad(q) if t == 1.0 => [q.p2 - q.p1, q.p2 - q.p0, kurbo::Vec2::ZERO],
        PathSeg::Cubic(c) if t == 0.0 => [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0],
        PathSeg::Cubic(c) if t == 1.0 => [c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0],
        PathSeg::Quad(q) => [q.deriv().eval(t).to_vec2(), kurbo::Vec2::ZERO, kurbo::Vec2::ZERO],
        PathSeg::Cubic(c) => [c.deriv().eval(t).to_vec2(), kurbo::Vec2::ZERO, kurbo::Vec2::ZERO],
        PathSeg::Line(l) => [l.p1 - l.p0, kurbo::Vec2::ZERO, kurbo::Vec2::ZERO],
    };
    candidates.into_iter().find_map(unit)
}

/// [`path_spacing`]'s sums for one line of Stair Step type, from its glyphs' origins `xs`, `ys` and
/// where they end along the line, `ends`. Stair Step's glyphs stay upright, so their matrices don't
/// show how the path turns; each origin lies on the path (all of them moved the same way by an
/// alignment), and a glyph's step is the path's length from its origin to the next. The path is taken
/// to be round through three origins in a row, which gives how far it turns over that step `t`; the
/// text engine makes the step `s` with `s + t × spacing = a`, `a` the glyph's advance.
fn stair_step_fit(xs: &[f64], ys: &[f64], ends: &[f64]) -> (f64, f64) {
    let origins: Vec<Point> = xs.iter().zip(ys).map(|(x, y)| Point::new(*x, *y)).collect();
    let (mut sum, mut turns) = (0.0, 0.0);
    for i in 0..origins.len().saturating_sub(1) {
        let (Some(p), Some(q)) = (origins.get(i), origins.get(i + 1)) else { continue };
        // The third origin: the one before, else the one after.
        let triple = match i.checked_sub(1).and_then(|h| origins.get(h)) {
            Some(o) => (*o, *p, *q, *o),
            None => match origins.get(i + 2) {
                Some(r) => (*p, *q, *r, *r),
                None => continue,
            },
        };
        let (a, b, c, third) = triple;
        // The inscribed angle at the third origin is half the arc's angle from `p` to `q`.
        let (to_p, to_q) = ((*p - third).hypot(), (*q - third).hypot());
        let sine = (b - a).cross(c - a) / (to_p * to_q);
        if !(sine.is_finite() && sine.abs() < 1.0) {
            continue;
        }
        let turn = 2.0 * sine.asin();
        let half = turn.abs() * 0.5;
        let chord = (*q - *p).hypot();
        let length = if half > 1e-9 { chord * half / half.sin() } else { chord };
        let advance = ends.get(i + 1).zip(ends.get(i)).map_or(f64::NAN, |(e1, e0)| e1 - e0);
        if turn.abs() <= 1.0 && length.is_finite() && advance.is_finite() {
            sum += (advance - length) * turn;
            turns += turn * turn;
        }
    }
    (sum, turns)
}

impl Story {
    /// A story of `text` with no frame or style, for tests that only look at its characters.
    #[cfg(test)]
    pub(super) fn of_characters(text: &str) -> Self {
        Story {
            text: text.to_string(),
            anchor: (0.0, 0.0),
            lines: vec![],
            laid_out: vec![],
            spacing: None,
            frames: vec![],
            paras: vec![],
            runs: vec![],
            kerns: vec![],
            path_spacing: None,
            vertical: false,
            tabs_left_out: false.into(),
        }
    }

    /// Point type of two spaces with a fill and an underline, for tests.
    #[cfg(test)]
    pub(super) fn of_underlined_spaces() -> Self {
        let mut story = tests::story("  \r", &[], &Para::default());
        story.runs[0].1.underline = true;
        story
    }

    /// Is frame `frame` of the story point type that draws nothing ([`Self::draws_nothing`]), which
    /// [`Self::node`] doesn't make?
    pub(super) fn blank_point(&self, frame: usize) -> bool {
        frame == 0 && matches!(self.frames.first(), Some(FrameKind::Point(_))) && self.draws_nothing()
    }

    /// The story's characters, in all its frames, with `\r` ending paragraphs and `\x03` ending lines.
    pub(super) fn characters(&self) -> &str {
        &self.text
    }

    /// The first frame's matrix, which carries its layout onto the canvas, else the identity.
    fn matrix(&self) -> [f64; 6] {
        match self.frames.first() {
            Some(FrameKind::Point(m) | FrameKind::Area(_, _, m) | FrameKind::OnPath { matrix: m, .. }) => *m,
            None => NO_MATRIX,
        }
    }

    /// The anchor of the story on the file's canvas: `(x, y)` in the units of the art, y up, given
    /// the canvas's centre `(tx, ty)` there ([`type_center`]).
    pub(super) fn place(&self, template: (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.matrix();
        to_art((a * self.anchor.0 + c * self.anchor.1 + e, b * self.anchor.0 + d * self.anchor.1 + f), template)
    }

    /// Each line's characters and where it starts (in the units of the art, y up): where the page
    /// draws the line when the type is shown.
    pub(super) fn line_starts(&self, template: (f64, f64)) -> Vec<(String, (f64, f64))> {
        let text: Vec<&str> = self.text.split(['\r', '\x03']).collect();
        self.line_places(template).enumerate().map(|(i, at)| (text.get(i).copied().unwrap_or_default().to_string(), at)).collect()
    }

    /// Does the file have where the first frame's lines start?
    pub(super) fn has_line_starts(&self) -> bool {
        !self.lines.is_empty()
    }

    /// Where each line starts, as [`Self::line_starts`] has it.
    fn line_places(&self, template: (f64, f64)) -> impl Iterator<Item = (f64, f64)> + '_ {
        let [a, b, c, d, e, f] = self.matrix();
        self.lines.iter().map(move |(lx, ly)| {
            // A vertical layout's lines run down the canvas, and each next one is further left.
            let (x, y) = if self.vertical { (self.anchor.0 - ly, self.anchor.1 + lx) } else { (self.anchor.0 + lx, self.anchor.1 + ly) };
            to_art((a * x + c * y + e, b * x + d * y + f), template)
        })
    }

    /// Roughly where the story's type lies on the document: its frame's box, or round its lines
    /// for point type (what the page draws of it lies there).
    pub(super) fn region(&self, template: (f64, f64), to_doc: Affine) -> Option<Rect> {
        let size = self.runs.iter().map(|(_, s)| s.size).fold(0.0, f64::max) * art_scale(to_doc);
        let bounds = |segments: &[[f64; 8]]| path_of(segments, template, to_doc).bounds();
        let r = match self.frames.first()? {
            FrameKind::Area(s, ..) => bounds(s)?,
            kind @ FrameKind::OnPath { segments, .. } => {
                // Stretched type stands off its path by as much as the stretch takes it.
                let size = size * frame_turn(kind, false).map_or(1.0, |(scale, turn)| scale * turn.spectral_norm());
                bounds(segments)?.inflate(size * 1.5, size * 1.5)
            }
            FrameKind::Point(m) => {
                // The frame's matrix scales the type along its lines and across them.
                let (run, rise) = (m[0].hypot(m[1]), m[2].hypot(m[3]));
                let (run, rise) = if self.vertical { (rise, run) } else { (run, rise) };
                let longest = self.text.split(['\r', '\x03']).map(|l| l.chars().count()).max().unwrap_or(0) as f64;
                let reach = (longest * size + size) * run;
                let size = size * rise;
                let points: Vec<Point> = self.line_starts(template).into_iter().map(|(_, (x, y))| to_doc * Point::new(x, y)).collect();
                let first = points.first().copied().unwrap_or_else(|| {
                    let (x, y) = self.place(template);
                    to_doc * Point::new(x, y)
                });
                // Along the baseline as far as a line reaches, across it a line and a half: turned
                // with the type (a dimension's label turned a quarter runs down the page).
                // (The canvas is y down, the art y up: see [`to_art`].)
                let along = to_doc * Point::new(m[0], -m[1]) - to_doc * Point::ZERO;
                let along = if along.hypot() > 1e-9 && along.is_finite() { along / along.hypot() } else { kurbo::Vec2::new(1.0, 0.0) };
                let across = kurbo::Vec2::new(-along.y, along.x);
                // Vertical type: its lines run down the page, a quarter turn from the baseline.
                let (along, across) = if self.vertical { (across, along) } else { (along, across) };
                let mut r = Rect::from_points(first, first);
                for p in points.iter().chain([&first]) {
                    for (t, n) in [(-reach, -1.5), (-reach, 1.5), (reach, -1.5), (reach, 1.5)] {
                        r = r.union_pt(*p + along * t + across * (n * size));
                    }
                }
                r
            }
        };
        r.is_finite().then_some(r)
    }

    /// Roughly where the type of the story's frame `frame` lies, as [`Self::region`] has it for the
    /// first one: area type in `own`, the box of its text object's own frame, or else in the story's.
    /// `None` for a frame the story doesn't have, and for type on a path in a frame after the first or
    /// with a path of its own, since the type stands off that path.
    pub(super) fn frame_region(&self, frame: usize, own: Option<Rect>, template: (f64, f64), to_doc: Affine) -> Option<Rect> {
        match (self.frames.get(frame)?, own) {
            (FrameKind::Area(..), Some(own)) => Some(own),
            (FrameKind::Area(segments, ..), None) => path_of(segments, template, to_doc).bounds(),
            (FrameKind::Point(_), _) | (FrameKind::OnPath { .. }, None) if frame == 0 => self.region(template, to_doc),
            _ => None,
        }
    }

    /// The story as the text object of its frame `frame` (`to_doc` takes the art's units onto the
    /// document, or into a symbol's space for type in a symbol), or `None` for the first frame of a
    /// story that draws nothing ([`Self::draws_nothing`]), or a frame [`frame_turn`] refuses. The first
    /// frame of threaded type holds the whole story, and the others no text.
    pub(super) fn node(&self, id: NodeId, frame: usize, template: (f64, f64), to_doc: Affine) -> Option<Node> {
        self.made_node(id, frame, template, to_doc, false)
    }

    /// For a story that draws nothing ([`Self::draws_nothing`]) in an area frame or on a path, an empty
    /// text object with that frame or path, as [`Self::node`] would make it, as VectorCraft's Type
    /// tool keeps such an empty frame (#85, #154). Its text is the story's, spaces kept. `None` for any
    /// other story or frame.
    pub(super) fn blank_frame_node(&self, id: NodeId, frame: usize, template: (f64, f64), to_doc: Affine) -> Option<Node> {
        self.draws_nothing().then(|| self.made_node(id, frame, template, to_doc, true)).flatten()
    }

    /// Has a run of the file gone without the paint of its art style for want of room (so far:
    /// making text objects takes it)?
    pub(super) fn paints_left_out(&self) -> bool {
        self.runs.iter().any(|(_, s)| [&s.fill_paint, &s.stroke_paint].into_iter().flatten().any(|p| p.left_out()))
    }

    /// Is the story's text nothing but spaces and line ends (`\r`, and `\x03`, a line break)?
    pub(super) fn is_blank(&self) -> bool {
        !self.text.chars().any(Self::draws_character)
    }

    /// Is the story blank ([`Self::is_blank`]), with no white space that draws something ([`Self::draws`])?
    pub(super) fn draws_nothing(&self) -> bool {
        self.is_blank() && !self.draws(|_| true)
    }

    /// Has the page outlines of the story ([`Self::outlined`]), where the file's type comes in as outlines?
    pub(super) fn has_outlines(&self, own_data: bool) -> bool {
        !self.is_blank() || self.outlined(own_data, |_| true)
    }

    /// Do any of the characters that the page has outlines of ([`Self::outlined`]) have a fill?
    pub(super) fn is_filled(&self, own_data: bool) -> bool {
        self.outlined(own_data, |s| s.fill.is_some())
    }

    /// Do any of the characters that the page has outlines of ([`Self::outlined`]) have a stroke?
    pub(super) fn is_stroked(&self, own_data: bool) -> bool {
        self.outlined(own_data, |s| s.stroke.is_some() && s.stroke_width > 0.0)
    }

    /// Has the page outlines of a character of the story whose run's style `paints` accepts? The page of a
    /// file whose editing data VectorCraft wrote (`own_data`) has no underlines or strikethroughs in
    /// vertical type or type on a path. It has no tab leaders in type on a path, nor in a story of white
    /// space alone, as VectorCraft writes such a story with a leader as outlines.
    fn outlined(&self, own_data: bool, paints: impl Fn(&Style) -> bool) -> bool {
        if !own_data {
            return self.draws(paints);
        }
        let off_path = self.frames.iter().any(|f| !matches!(f, FrameKind::OnPath { .. }));
        self.draws_with(off_path && !self.vertical, off_path && !self.is_blank(), paints)
    }

    fn draws_character(c: char) -> bool {
        !c.is_whitespace() && c != '\x03'
    }

    /// Is `c`, in a run of style `style`, white space with an underline or a strikethrough on it
    /// ([`takes_line`])?
    fn is_lined(c: char, style: &Style) -> bool {
        (style.underline || style.strikethrough) && takes_line(c)
    }

    /// The story's characters, each with its run's style, without the `\r` that ends the last paragraph.
    /// The last style covers any remaining characters, as in `made_node`.
    fn styled(&self) -> impl Iterator<Item = (char, &Style)> {
        let styles = self.runs.iter().flat_map(|(count, style)| std::iter::repeat_n(style, *count));
        let remaining = self.runs.last().into_iter().flat_map(|(_, last)| std::iter::repeat(last));
        self.text.strip_suffix('\r').unwrap_or(&self.text).chars().zip(styles.chain(remaining))
    }

    /// Has the story a character that draws something and whose run's style `paints` accepts? A letter
    /// draws something, and so do a space or a tab with an underline or a strikethrough ([`takes_line`])
    /// and a tab in a paragraph that has a tab stop with a leader.
    fn draws(&self, paints: impl Fn(&Style) -> bool) -> bool {
        self.draws_with(true, true, paints)
    }

    /// [`Self::draws`], with the underlines and strikethroughs of spaces and tabs counted only for `lines`,
    /// and the leaders of tabs only for `leaders`.
    fn draws_with(&self, lines: bool, leaders: bool, paints: impl Fn(&Style) -> bool) -> bool {
        self.styled().any(|(c, style)| (Self::draws_character(c) || (lines && Self::is_lined(c, style))) && paints(style))
            || (leaders && self.text.contains('\t') && self.led_tabs().any(&paints))
    }

    /// The style of each tab in a paragraph that has a tab stop with a leader.
    fn led_tabs(&self) -> impl Iterator<Item = &Style> {
        let led: Vec<bool> = self.paras.iter().map(|(_, para)| para.tabs.iter().any(|stop| !stop.leader.trim().is_empty())).collect();
        // One for each character of a paragraph and one for its end, which is no tab.
        let leaders = self
            .paragraph_runs(self.text.split(['\r', '\n']))
            .flat_map(move |(p, run)| std::iter::repeat_n(led.get(run) == Some(&true), p.chars().count() + 1));
        self.styled().zip(leaders).filter(|((c, _), led)| *led && *c == '\t').map(|((_, style), _)| style)
    }

    /// The scale the text object made from frame `frame` takes from that frame's own matrix, before
    /// the document's art scale ([`Self::node`] multiplies sizes and spacings by both), or `None`
    /// when no text object is made from that frame.
    pub(super) fn own_scale(&self, frame: usize) -> Option<f64> {
        frame_turn(self.frames.get(frame)?, frame > 0).map(|(scale, _)| scale)
    }

    /// Do the lengths that making the type clamps (the weights of its strokes, and an area's gutters
    /// and first baseline minimum) fit at the frame's scale in the document?
    pub(super) fn clamped_lengths_fit(&self, frame: usize, to_doc: Affine) -> bool {
        let Some(scale) = self.own_scale(frame) else { return true };
        let scale = scale * art_scale(to_doc);
        if !self.blank_point(frame) {
            let mut remaining = if frame == 0 { self.text.strip_suffix('\r').unwrap_or(&self.text).chars().count() } else { 0 };
            // An empty frame keeps the first run's style.
            let runs = if remaining == 0 { &self.runs[..self.runs.len().min(1)] } else { &self.runs[..] };
            for (index, (n, st)) in runs.iter().enumerate() {
                // The last run's style also covers any characters beyond the run lengths.
                if (*n != 0 || index + 1 == runs.len()) && st.stroke.is_some() && st.stroke_width * scale > vectorcraft_doc::MAX_COORD {
                    return false;
                }
                remaining = remaining.saturating_sub(*n);
                if remaining == 0 {
                    break;
                }
            }
        }
        let Some(FrameKind::Area(_, options, _)) = self.frames.get(frame) else { return true };
        [options.column_gutter, options.row_gutter, options.first_baseline.map(|(_, min)| min)]
            .into_iter()
            .flatten()
            .all(|length| area_length_fits(length * scale))
    }

    /// [`Self::node`], with `blank_frame` for a blank story in an area frame or on a path too.
    fn made_node(&self, id: NodeId, frame: usize, template: (f64, f64), to_doc: Affine, blank_frame: bool) -> Option<Node> {
        let kind = self.frames.get(frame)?;
        let threaded = frame > 0;
        let (scale, turn) = frame_turn(kind, threaded)?;
        let (scale, xf, kind) = match kind {
            FrameKind::Point(_) => {
                let (x, y) = self.place(template);
                let at = to_doc * Point::new(x, y);
                (scale, Affine::translate(at.to_vec2()) * turn, TextKind::Point)
            }
            // Turned area type keeps its turn: its lines run along the turned frame, which is kept
            // in the text's own space (the frame on the canvas turned back).
            FrameKind::Area(s, _, _) => (scale, turn, TextKind::Area { frame: path_of(s, template, to_doc).transformed(turn.inverse()) }),
            FrameKind::OnPath { segments, start, end, options, .. } => {
                let n = segments.len() as f64;
                // Stretched or mirrored type keeps its path in the type's own space, where the brackets are
                // measured and the glyphs are laid out.
                let to_own = turn.inverse() * to_doc;
                // A closed path keeps its end bracket wherever it is (the same place as the start: a
                // full turn, see `TextKind::path_span`); an open one's end at its end is none, unless
                // a flip makes it the place the type starts.
                let end = (closed(segments) || options.flip || *end < n - 0.02).then(|| length_fraction(segments, *end, template, to_own));
                (
                    scale,
                    turn,
                    TextKind::OnPath { path: path_of(segments, template, to_own), start: length_fraction(segments, *start, template, to_own), end },
                )
            }
        };
        // A `\x03` ends a line inside its paragraph: a forced line break (U+2028), which the
        // paragraph's style runs over.
        let text: String = if threaded {
            String::new()
        } else {
            // The `\r` that ends the story's last paragraph; one before it ends a paragraph, and the
            // empty paragraph after it is the story's last.
            self.text
                .strip_suffix('\r')
                .unwrap_or(&self.text)
                .chars()
                .map(|c| match c {
                    '\r' => '\n',
                    '\x03' => '\u{2028}',
                    c => c,
                })
                .collect()
        };
        // A story that draws nothing isn't made here: the page may still have type for its object. What
        // is left of one, an area frame or a path, is made by [`Self::blank_frame_node`].
        if !threaded && !(blank_frame && !matches!(kind, TextKind::Point)) && self.draws_nothing() {
            return None;
        }
        // The text document measures in the art's units too: the document's scale carries its
        // sizes and spacings onto the page (a Large Canvas copy is written at 1:10; #2031).
        let scale = scale * art_scale(to_doc);
        // Patterns and gradients, placed in art space, go where the type's own place goes, onto the
        // document or into a symbol's space (`to_doc`), wherever the type's text space is (`xf`'s
        // determinant is 1, or -1 when it mirrors, so it can be inverted; type whose pattern or
        // gradient doesn't place there keeps its colour, see `char_style`).
        let to_text = xf.inverse() * to_doc;
        let chars: Vec<char> = text.chars().collect();
        let mut runs = vec![];
        let mut kerns = Kerns::new(&self.kerns);
        let mut from = 0usize;
        // A style is made for each text run it goes into, no other: its paints take room. The empty run
        // of a thread's later frame paints nothing and takes the style of the text that flows into it, so
        // it leaves the room for paints to others. A blank story's frame can be left alone in the
        // document, so it keeps its pattern and swatch, whose copies are only names.
        let flows = threaded && !self.is_blank();
        // Automatic kerning sets East Asian characters on their proportional widths; a run without any
        // has nothing to set on them.
        let style = |st: &Style, text: &str| CharStyle {
            proportional_metrics: st.auto_kerning == AutoKerning::Metrics && text.chars().any(vectorcraft_text::is_cjk),
            ..char_style(st, scale, to_text, |p| !flows && !(threaded && p.is_gradient()))
        };
        for (n, st) in &self.runs {
            let to = from.saturating_add(*n).min(chars.len());
            kerns.split(&chars, from, to, |text| style(st, text), &mut runs);
            from = to;
        }
        if from < chars.len() {
            let last = self.runs.last().map(|r| &r.1)?;
            kerns.split(&chars, from, chars.len(), |text| style(last, text), &mut runs);
        }
        let first = self.runs.first().map(|r| &r.1)?;
        let mut t = TextObject::point(Point::ZERO, "", if runs.is_empty() { style(first, "") } else { CharStyle::default() });
        if !runs.is_empty() {
            t.runs = runs;
        }
        let paras: Vec<ParaStyle> = self.paragraph_styles(&text, scale);
        t.para = paras.first().cloned().unwrap_or_default();
        if paras.len() > 1 && paras.iter().any(|p| *p != t.para) {
            t.paras = paras;
        }
        if matches!(kind, TextKind::OnPath { .. }) && !threaded {
            t.path_spacing = self.path_spacing.unwrap_or(0.0) * scale;
        }
        // Each frame of a thread keeps its own options.
        match self.frames.get(frame) {
            Some(FrameKind::Area(_, options, _)) => options.apply(&mut t.area, scale),
            Some(FrameKind::OnPath { options, .. }) => {
                t.path_effect = options.effect;
                t.path_align = options.align;
            }
            _ => {}
        }
        t.vertical = self.vertical;
        t.kind = kind;
        t.cap_height_lines = matches!(t.kind, TextKind::Area { .. });
        t.xf = xf;
        self.keep_lines(&mut t);
        self.keep_spacing(&mut t);
        Some(Node::new(id, NodeKind::Text(Box::new(t))))
    }

    /// Keep the lines the file laid area type `t` out in ([`vectorcraft_doc::SourceLines`]), when it
    /// is one frame's and some line of it ends inside a paragraph, or its frame isn't an upright box:
    /// where a line of a paragraph of its own goes there depends on the file's layout too.
    fn keep_lines(&self, t: &mut TextObject) {
        if !matches!(self.frames.as_slice(), [FrameKind::Area(..)]) {
            return;
        }
        let text = t.plain_text();
        // Where each character starts in the text, and where the text ends.
        let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        let (mut ends, mut hyphens, mut wraps) = (vec![], vec![], false);
        for &(end, hyphen) in &self.laid_out {
            // The `\r` that ends the story isn't in the text.
            let Some(&byte) = starts.get(end).or(starts.last()) else { continue };
            let before = text.get(..byte).and_then(|t| t.chars().next_back());
            wraps |= byte < text.len() && !matches!(before, Some('\n' | '\u{2028}'));
            ends.push(byte);
            if hyphen {
                hyphens.push(byte);
            }
        }
        ends.dedup();
        if wraps || (!ends.is_empty() && t.in_shaped_frame()) {
            t.keep_source_lines(ends, hyphens);
            let unset = self.paras.iter().all(|(_, p)| p.every_line.is_none());
            t.source_lines.iter_mut().for_each(|lines| lines.composer_unset = unset);
        }
    }

    /// Keep the spacing the file set type `t` with ([`vectorcraft_doc::SourceSpacing`]), when it is
    /// one frame's: the Optical kerning after its characters, and that it has no ligatures where a
    /// font may form one.
    fn keep_spacing(&self, t: &mut TextObject) {
        let ([_], Some(spacing)) = (self.frames.as_slice(), &self.spacing) else { return };
        let text = t.plain_text();
        let separate = spacing.separate && LIGATURE_PAIRS.iter().any(|pair| text.contains(pair));
        t.keep_source_spacing(self.optical_spaces(&spacing.spaces, &text), separate);
    }

    /// The Optical kerning that the layout's `spaces` hold after the characters of the story's plain
    /// text `text`. `None` without Optical kerning, and when a run of it is set in a way its spaces
    /// aren't shares of its size alone (another Horizontal Scale, small capitals, a position, Insert
    /// Aki): the type is measured as other type is.
    fn optical_spaces(&self, spaces: &[LaidSpace], text: &str) -> Option<OpticalSpacing> {
        let optical = |s: &Style| s.auto_kerning == AutoKerning::Optical;
        let measured = |s: &Style| {
            s.size > 0.0 && s.h_scale == 1.0 && s.caps != 1 && s.position == CharPosition::Normal && s.aki_left == 0.0 && s.aki_right == 0.0
        };
        if !self.runs.iter().any(|(_, s)| optical(s)) || self.runs.iter().any(|(_, s)| optical(s) && !measured(s)) {
            return None;
        }
        // The run each character is in, and its manual kerning, which stands in for the Optical.
        let mut runs = self.runs.iter().scan(0usize, |end, (n, style)| {
            *end = end.saturating_add(*n);
            Some((*end, style))
        });
        let mut kerns = self.kerns.iter().scan(0usize, |end, (n, kern)| {
            *end = end.saturating_add(*n);
            Some((*end, kern))
        });
        let (mut run, mut kern) = (runs.next(), kerns.next());
        let (_, last_style) = self.runs.last()?;
        // In the order of their characters. The `\r` that ends the story isn't in the text.
        let mut spaces = spaces.iter().peekable();
        let mut out = OpticalSpacing::default();
        let mut chars = text.char_indices().enumerate().peekable();
        while let Some((at, (byte, _))) = chars.next() {
            let space = spaces.next_if(|space| space.char == at);
            while run.is_some_and(|(end, _)| end <= at) {
                run = runs.next();
            }
            while kern.is_some_and(|(end, _)| end <= at) {
                kern = kerns.next();
            }
            let style = run.map_or(last_style, |(_, style)| style);
            if !optical(style) {
                continue;
            }
            let manual = kern.is_some_and(|(_, k)| k.is_some());
            let share = match (manual, space.map(|s| s.adjustment)) {
                (true, _) | (_, Some(SpacingAdjustment::Unknown)) => None,
                (_, Some(SpacingAdjustment::Kerning(space))) => Some(space / style.size * 1000.0),
                (_, Some(SpacingAdjustment::Fixed(space))) => Some(space / style.size * 1000.0 - style.tracking),
                (_, None) => continue,
            };
            let share = share.map(|s| (s * 1000.0).round() / 1000.0).filter(|s| s.abs() < OpticalSpacing::MAX_ABS);
            match share {
                Some(s) if s != 0.0 => out.spaces.push((byte, s)),
                None if chars.peek().is_some() => out.unknown.push(byte),
                _ => {}
            }
        }
        Some(out)
    }

    /// Flips type on a path (`node`, made from frame `frame`) when its frame keeps Flip on. The
    /// frame's path runs as it did before the flip, so this runs once, on the path the object ends
    /// up with.
    pub(super) fn flip_on_path(&self, node: &mut Node, frame: usize) {
        if let Some(FrameKind::OnPath { options: PathFrame { flip: true, .. }, .. }) = self.frames.get(frame)
            && let NodeKind::Text(t) = &mut node.kind
        {
            t.flip_on_path();
        }
    }

    /// Spaces type on a path (`node`, made from frame `frame` and placed on the path it ends up with,
    /// flipped or not) whose first frame's layout keeps no glyph positions, by the number its frame's
    /// options keep at key 4 ([`PathFrame::spacing`]), at its share of it ([`spacing_share`]), for
    /// Rainbow type aligned by its baseline, or by its ascender with a number below 0. The side is how
    /// the path turns under the stretch between its brackets. Other effects and alignments, a number
    /// above 0 aligned by the ascender (no file read so far has one), vertical type, a frame without the number, a path that
    /// doesn't turn there, and a layout with positions (its fit is already the spacing) are left as
    /// they are.
    pub(super) fn space_on_path(&self, node: &mut Node, frame: usize, to_doc: Affine) {
        let Some(FrameKind::OnPath { options, .. }) = self.frames.get(frame) else { return };
        if frame > 0 || self.path_spacing.is_some() || self.vertical {
            return;
        }
        let aligned = options.align == PathAlign::Baseline || (options.align == PathAlign::Ascender && options.spacing < 0.0);
        if options.effect != PathEffect::Rainbow || !aligned || options.spacing == 0.0 {
            return;
        }
        let NodeKind::Text(t) = &mut node.kind else { return };
        let (TextKind::OnPath { path, .. }, Some((from, to))) = (&t.kind, t.kind.path_span()) else { return };
        let turn = turn_under(&path.to_bezpath(), from, to);
        if turn.abs() <= STRAIGHT_TURN {
            return;
        }
        let share = spacing_share(turn * options.spacing > 0.0);
        // The number is in the frame's own space, as its layout is (it is mostly the layout's
        // ascent, key 14): the frame's matrix and the art scale it as they scale the type and a
        // fitted spacing (`Self::made_node`).
        let Some(own) = self.own_scale(frame) else { return };
        t.path_spacing = options.spacing * share * own * art_scale(to_doc);
    }

    /// Area type that the file lays lines out in, in a frame too short for its first line as it is
    /// laid out here: a font that isn't available shows in the fallback font, whose lines may be
    /// taller, and type that doesn't fit its frame isn't drawn. The frame grows by what the first
    /// line needs (`vectorcraft_text::fit_first_line`). It keeps its top for Top and Justify, its
    /// bottom for Bottom, and its center for Center. Whether it grew.
    pub(super) fn fit_first_line(&self, t: &mut TextObject) -> bool {
        !self.lines.is_empty() && vectorcraft_text::fit_first_line(vectorcraft_text::FontDb::global(), t)
    }

    /// Area type of one frame that the file lays more lines out in than fit here: in the fallback
    /// font, or a last line whose descent the file lets pass the frame's bottom. The frame grows
    /// by their deepest descent or by the least height that lays out the file's lines when the
    /// descent isn't enough (`vectorcraft_text::fit_lines`), as with a fallback font that gives
    /// each line a little more height (#2769). It keeps its top for Top and Justify, its bottom
    /// for Bottom, and its center for Center. The first frame of a threaded story grows only by
    /// its lines' deepest descent, when the file's layout has the characters of its lines and
    /// the extra room takes no text from later frames. Whether it grew.
    pub(super) fn fit_last_lines(&self, t: &mut TextObject) -> bool {
        let db = vectorcraft_text::FontDb::global();
        let (first, last) = match self.frames.as_slice() {
            [FrameKind::Area(..)] => return vectorcraft_text::fit_lines(db, t, self.lines.len()),
            [FrameKind::Area(..), ..] => (t.kind.clone(), self.laid_out.last()),
            _ => return false,
        };
        let Some(&(chars, _)) = last else { return false };
        if !vectorcraft_text::fit_source_lines(db, t, self.laid_out.len()) {
            return false;
        }
        let text = t.plain_text();
        let end = text.char_indices().nth(chars).map_or(text.len(), |(at, _)| at);
        // Counted with the paragraph break that ends the last line, which an empty paragraph is alone.
        if vectorcraft_text::thread::shown_bytes(db, t) > end {
            if let TextKind::Area { frame } = first {
                t.reframe(frame);
            }
            return false;
        }
        true
    }

    /// How much of its text the file shows in `t`, area type of one frame made from this story: up to
    /// the last character that the file's layout sets ([`laid_out_lines`]), or, when the layout doesn't
    /// count its characters, its number of lines. The layout of a threaded story is read for its first
    /// frame alone, whose text can move on to the next: that has none.
    pub(super) fn shown_text(&self, t: &TextObject) -> Option<ShownText> {
        if !matches!((self.frames.as_slice(), &t.kind), ([FrameKind::Area(..)], TextKind::Area { .. })) {
            return None;
        }
        Some(self.laid_out.last().map_or(ShownText::Lines(self.lines.len()), |&(chars, _)| ShownText::Characters(chars)))
    }

    /// Were tab stops past [`MAX_STORY_TABS`] left out of its paragraphs (so far: making its text
    /// object counts them again)?
    pub(super) fn tabs_left_out(&self) -> bool {
        self.tabs_left_out.get()
    }

    /// Is a run set in a font whose name is cut short ([`DocFont::cut`])?
    pub(super) fn font_names_cut(&self) -> bool {
        self.runs.iter().any(|(_, s)| s.font_name_cut)
    }

    /// Does a paragraph have a Kinsoku set VectorCraft doesn't have ([`Para::kinsoku_custom`])?
    pub(super) fn kinsoku_sets_left_out(&self) -> bool {
        self.paras.iter().any(|(_, p)| p.kinsoku_custom)
    }

    /// Does a paragraph have a Mojikumi set VectorCraft doesn't have ([`Para::mojikumi_custom`])?
    pub(super) fn mojikumi_sets_left_out(&self) -> bool {
        self.paras.iter().any(|(_, p)| p.mojikumi_custom)
    }

    /// Area type (`node`, the story's first frame as [`Self::node`] makes it with `template` and
    /// `to_doc`) whose lines the file lays out higher or lower than they are laid out here, as its
    /// page draws them: the first line goes where the file has it, and with Justify the last one
    /// too. The app that wrote the file measures its First Baseline and its vertical alignment by
    /// other heights of the font. Both options stay the file's, and the distance is kept as a share
    /// of the line's ascent ([`vectorcraft_doc::LineShift`]).
    ///
    /// A first line farther than its ascent from where the top of a frame `frame` without a First
    /// Baseline of its own puts it has its baseline fixed where the file has it. Lines stay where
    /// Center or Bottom puts them when the file has another number of them, or has one in another row
    /// or column. Type that has a line shift already keeps it. Whether any line was moved.
    pub(super) fn place_first_line(&self, node: &mut Node, frame: usize, template: (f64, f64), to_doc: Affine) -> bool {
        use vectorcraft_doc::{FirstBaseline, LineShift, VerticalAlign};
        let NodeKind::Text(t) = &mut node.kind else { return false };
        // The lines are the first frame's.
        if frame > 0 || !matches!(t.kind, TextKind::Area { .. }) || t.area.line_shift.is_some() {
            return false;
        }
        // In the text's own space, where its lines are laid out (turned area type's is turned).
        let to_text = t.xf.inverse() * to_doc;
        let places: Vec<Point> = self.line_places(template).map(|(x, y)| to_text * Point::new(x, y)).collect();
        let Some(&first_place) = places.first() else { return false };
        let (vertical, kind, align) = (t.vertical, t.area.first_baseline, t.area.vertical_align);
        // A frame too short for its lines leaves them out: as they need it (see `fit_first_line` and
        // `fit_last_lines`).
        let mut probe = TextObject::clone(t);
        vectorcraft_text::fit_first_line(vectorcraft_text::FontDb::global(), &mut probe);
        if align != VerticalAlign::Top {
            self.fit_last_lines(&mut probe);
        }
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
        let Some(first) = laid.lines.first().filter(|l| l.region == 0) else { return false };
        // How much lower the file has a line than it is laid out here, when it isn't in the same place.
        let off =
            |at: Point, line: &vectorcraft_text::LineInfo| Some(baseline_at(vertical, at, line) - line.baseline).filter(|by| by.abs() > SAME_LINE);
        let share = |by: f64| Some(by / first.ascent).filter(|part| part.abs() <= LineShift::MAX);
        // Does the file have as many lines, each in the row and column it is in here?
        let one_cell = (t.area.rows, t.area.columns) == (1, 1);
        let in_their_cells = || {
            // The cells that the first one has beside it along the lines.
            let across = |r: &Rect| if vertical { r.x0 } else { r.y0 };
            let Some(first) = laid.frames.first().map(across) else { return false };
            let beside: Vec<Rect> = laid.frames.iter().filter(|r| (across(r) - first).abs() < SAME_LINE).copied().collect();
            places.iter().zip(&laid.lines).all(|(at, line)| {
                let cell = laid.frames.get(line.region);
                cell.is_some_and(|cell| starts_in_cell(vertical, *at, line, *cell, &beside))
            })
        };
        let same_lines = places.len() == laid.lines.len() && (one_cell || in_their_cells());
        let (mut of_first, mut of_last) = (0.0, 0.0);
        match (off(first_place, first), align) {
            (Some(by), VerticalAlign::Center | VerticalAlign::Bottom) if same_lines => of_first = share(by).unwrap_or(0.0),
            // (A first baseline at its minimum, as Fixed is, stays there.)
            (Some(by), VerticalAlign::Top | VerticalAlign::Justify) if first.first_baseline > t.area.first_baseline_min => {
                let hung = hung_baseline(probe, first, first.baseline + by);
                let own = matches!(self.frames.first(), Some(FrameKind::Area(_, AreaFrame { first_baseline: Some(_), .. }, _)));
                match share(hung - first.first_baseline).filter(|_| hung > 0.0) {
                    Some(part) => of_first = part,
                    None if !own && hung > 0.0 && hung.is_finite() => {
                        (t.area.first_baseline, t.area.first_baseline_min) = (FirstBaseline::Fixed, hung);
                    }
                    None => {}
                }
            }
            _ => {}
        }
        // The file doesn't tell which line is the last of each row or column.
        if align == VerticalAlign::Justify
            && same_lines
            && places.len() > 1
            && one_cell
            && let (Some(&place), Some(last)) = (places.last(), laid.lines.last())
        {
            of_last = off(place, last).and_then(share).unwrap_or(0.0);
        }
        let first_baseline = t.area.first_baseline;
        let moved = (of_first, of_last) != (0.0, 0.0);
        t.area.line_shift = moved.then_some(LineShift { first_baseline, vertical_align: align, first: of_first, last: of_last });
        moved || first_baseline != kind
    }

    /// The style of each paragraph of `text` (paragraphs split at `\n`).
    fn paragraph_styles(&self, text: &str, scale: f64) -> Vec<ParaStyle> {
        let mut out = Vec::with_capacity(text.split('\n').count());
        let mut budget = MAX_STORY_TABS;
        for (_, run) in self.paragraph_runs(text.split('\n')) {
            let mut style = self.paras.get(run).map_or_else(|| para_style(&Para::default(), scale), |r| para_style(&r.1, scale));
            if spend_tabs(&mut style.tabs, &mut budget) {
                self.tabs_left_out.set(true);
            }
            out.push(style);
        }
        out
    }

    /// Each of `paragraphs`, the story's without the characters that end them, with the index in `paras` of
    /// the run whose style it takes: the run it starts in, or one without characters before that. A
    /// paragraph after the last run has the number of runs.
    fn paragraph_runs<'t>(&self, paragraphs: impl Iterator<Item = &'t str>) -> impl Iterator<Item = (&'t str, usize)> {
        let characters = move |run: usize| self.paras.get(run).map_or(0, |r| r.0);
        let (mut run, mut left) = (0, characters(0));
        paragraphs.map(move |p| {
            let at = run;
            // Each paragraph and its ending `\r` count.
            let mut used = p.chars().count() + 1;
            while used > 0 && run < self.paras.len() {
                let taken = left.min(used);
                (left, used) = (left - taken, used - taken);
                if left == 0 {
                    run += 1;
                    left = characters(run);
                }
            }
            (p, at)
        })
    }
}

/// The manual kerning of a story (`list`: key 8 of its text): each run's characters and value
/// (thousandths of an em), `None` for a run without one (its style's kerning) or with a value
/// that can't be read. Neighbouring runs of one value are one run. Empty without the key, and past
/// [`MAX_KERN_RUNS`] runs the characters keep their style's kerning.
fn manual_kerning(list: Option<&Val>) -> Vec<(usize, Option<f64>)> {
    let mut kerns: Vec<(usize, Option<f64>)> = vec![];
    for run in list.and_then(|k| k.get("0")).map(Val::list).unwrap_or_default().iter().take(MAX_KERN_RUNS) {
        let Some(n) = run.get("1").and_then(Val::num).filter(|n| *n >= 0.0 && n.fract() == 0.0) else { break };
        let value = run.get("0").and_then(|v| v.get("0")).and_then(Val::num).filter(|v| v.abs() < 1e5);
        match kerns.last_mut() {
            Some((count, last)) if *last == value => *count = count.saturating_add(n as usize),
            _ => kerns.push((n as usize, value)),
        }
    }
    if kerns.iter().all(|(_, v)| v.is_none()) {
        kerns.clear();
    }
    kerns
}

/// A walk along a story's manual kerning runs ([`Story::kerns`]), as its style runs are made into
/// text runs.
struct Kerns<'a> {
    runs: &'a [(usize, Option<f64>)],
    /// The run at the walk and the character it starts at.
    at: usize,
    start: usize,
}

impl<'a> Kerns<'a> {
    fn new(runs: &'a [(usize, Option<f64>)]) -> Self {
        Self { runs, at: 0, start: 0 }
    }

    /// Push the characters `from..to` of `chars` (`from` no earlier than any before) onto `out`,
    /// each in the style `style` makes for them, as a text run for each manual kerning they have.
    /// Characters without one keep the style's own kerning.
    fn split(&mut self, chars: &[char], from: usize, to: usize, style: impl Fn(&str) -> CharStyle, out: &mut Vec<TextRun>) {
        let mut at = from;
        while at < to {
            while let Some((n, _)) = self.runs.get(self.at)
                && self.start.saturating_add(*n) <= at
            {
                self.start = self.start.saturating_add(*n);
                self.at += 1;
            }
            let (end, kerning) = match self.runs.get(self.at) {
                Some((n, kerning)) => (self.start.saturating_add(*n).min(to), *kerning),
                None => (to, None),
            };
            let piece: String = chars.get(at..end).unwrap_or_default().iter().collect();
            if !piece.is_empty() {
                let style = style(&piece);
                out.push(TextRun::new(piece, CharStyle { kerning: kerning.or(style.kerning), ..style }));
            }
            at = end;
        }
    }
}

/// The paragraph style of paragraph attributes `p`, its lengths (indents, spacing, the
/// hyphenation zone) scaled by `scale`, as sizes are.
fn para_style(p: &Para, scale: f64) -> ParaStyle {
    ParaStyle {
        justify: match p.justify {
            0 if p.rtl => Justify::Right,
            1 if p.rtl => Justify::Left,
            1 => Justify::Right,
            2 => Justify::Center,
            3 if p.rtl => Justify::JustifyRight,
            4 if p.rtl => Justify::JustifyLeft,
            3 => Justify::JustifyLeft,
            4 => Justify::JustifyRight,
            5 => Justify::JustifyCenter,
            6 => Justify::JustifyAll,
            _ => Justify::Left,
        },
        left_indent: p.left_indent * scale,
        right_indent: p.right_indent * scale,
        first_line_indent: p.first_indent * scale,
        space_before: p.space_before * scale,
        space_after: p.space_after * scale,
        hyphenate: p.hyphenate,
        hyphenation: HyphenationOptions { zone: p.hyphenation.zone * scale, ..p.hyphenation.clone() },
        tabs: p.tabs.iter().map(|t| TabStop { position: t.position * scale, ..t.clone() }).collect(),
        // A right-to-left paragraph lays its text out from the right whatever letters it has
        // (" 120.5 mm " reads "mm 120.5"); without the key, from its first strong letter.
        direction: p.rtl.then_some(ParaDirection::RightToLeft),
        style_name: p.style_name.clone(),
        justification: {
            let d = JustificationOptions::default();
            let [word, letter, glyph] = p.spacing;
            let mut j = JustificationOptions {
                word_spacing: word.map_or(d.word_spacing, |v| v.map(justification_percent)),
                letter_spacing: letter.map_or(d.letter_spacing, |v| v.map(justification_percent)),
                glyph_scaling: glyph.map_or(d.glyph_scaling, |v| v.map(justification_percent)),
                auto_leading: p.auto_leading.map_or(d.auto_leading, justification_percent),
                single_word: match p.single_word {
                    Some(0) if p.rtl => SingleWordJustify::AlignRight,
                    Some(1) if p.rtl => SingleWordJustify::AlignLeft,
                    Some(0) => SingleWordJustify::AlignLeft,
                    Some(1) => SingleWordJustify::AlignRight,
                    Some(2) => SingleWordJustify::AlignCenter,
                    _ => SingleWordJustify::FullJustify,
                },
            };
            // Out of range or out of order, as `text.setFormat` would refuse them.
            j.keep_in_range();
            j
        },
        kinsoku: p.kinsoku.unwrap_or_default(),
        kinsoku_type: p.kinsoku_type.unwrap_or_default(),
        burasagari: p.burasagari.unwrap_or_default(),
        bunri_kinshi: p.bunri_kinshi,
        roman_hanging: p.roman_hanging,
        kurikaeshi_moji_shori: p.kurikaeshi,
        composer: match p.every_line {
            Some(true) => Composer::EveryLine,
            Some(false) => Composer::SingleLine,
            None => Composer::default(),
        },
        mojikumi: p.mojikumi.unwrap_or_default(),
        ..ParaStyle::default()
    }
}

/// Does a fill or stroke keep its pattern placed by `xf`: a transform that can be inverted, or one that
/// flattens the tile, with which the pattern paints nothing? A transform that is nearly flat, or whose
/// numbers or determinant are past the range of numbers, does not.
pub(super) fn pattern_places(xf: &Affine) -> bool {
    crate::ai_ops::pattern_inverts(*xf) || crate::ai_ops::pattern_paints_nothing(*xf)
}

/// The character style of character attributes `s`: its font from the fonts the app has (the
/// installed copy its font record names, [`DocFont::font`]), its lengths (size, leading, baseline
/// shift, stroke width) scaled by `scale`, its patterns and gradients placed in the type's text
/// space by `to_text` (art space → its text space), and its swatch colours linked to their swatches.
/// A paint of an art style that `takes` turns down isn't copied, and one that can't be placed there
/// or that the file has no more room for doesn't paint ([`TypePaint::copy`]): the colour of key 0
/// does.
fn char_style(s: &Style, scale: f64, to_text: Affine, takes: impl Fn(&TypePaint) -> bool) -> CharStyle {
    let (family, style, version, postscript) =
        s.font.clone().unwrap_or_else(|| (CharStyle::default().font_family, "Regular".to_string(), None, None));
    // A fill or stroke that is on takes its style's paint in place of its colour.
    let paint = |color: Option<Color>, styled: &Option<Arc<TypePaint>>| {
        let Some(color) = color else { return Paint::None };
        let styled = styled.as_ref().filter(|p| takes(p));
        styled.and_then(|p| p.copy(to_text)).unwrap_or_else(|| Paint::solid(color))
    };
    let mut style = CharStyle {
        style_name: s.style_name.clone(),
        font_family: family,
        font_style: style,
        font_version: version,
        font_postscript: postscript,
        size: s.size * scale,
        // Auto leading stays auto: the layout gives each line the paragraph's share of the largest
        // type on it, as the file's own layout does ("The largest leading value in a line of type
        // determines the leading for that line": https://helpx.adobe.com/illustrator/using/line-character-spacing.html).
        leading: s.leading.map(|l| l * scale),
        tracking: s.tracking,
        // The story's manual kerning, when it has any here, takes this one's place ([`Kerns::split`]).
        kerning: (s.auto_kerning == AutoKerning::Off).then_some(0.0),
        optical_kerning: s.auto_kerning == AutoKerning::Optical,
        baseline_shift: s.baseline_shift * scale,
        rotation: s.rotation,
        h_scale: s.h_scale * 100.0,
        v_scale: s.v_scale * 100.0,
        fill: paint(s.fill, &s.fill_paint),
        overprint_fill: s.overprint_fill,
        stroke: paint(s.stroke, &s.stroke_paint),
        // A stroke's attributes draw nothing in type without one. A stroke given to it has them.
        stroke_width: s.stroke_width * scale,
        stroke_cap: s.stroke_cap,
        stroke_join: s.stroke_join,
        stroke_miter_limit: s.stroke_miter_limit,
        overprint_stroke: s.overprint_stroke,
        all_caps: s.caps == 2,
        small_caps: (s.caps == 1).then_some(s.small_caps_size),
        position: s.position,
        tate_chu_yoko: s.tate_chu_yoko,
        standard_vertical_roman: s.standard_vertical_roman,
        language: s.language.map(str::to_owned),
        // In ems of the type's own size, so the art's scale does not apply.
        aki_left: s.aki_left,
        aki_right: s.aki_right,
        underline: s.underline,
        strikethrough: s.strikethrough,
        features: s.open_type.tags(),
        ..CharStyle::default()
    };
    style.keep_stroke_in_range();
    style
}

/// How many document points one unit of the art is: `to_doc`'s scale, which carries the art's
/// lengths onto the document (10 for a Large Canvas copy written at 1:10; see `ai::read`).
pub(super) fn art_scale(to_doc: Affine) -> f64 {
    let [a, b, ..] = to_doc.as_coeffs();
    (a * a + b * b).sqrt().max(1e-9)
}

/// Character keys already interpreted by `Texts::style`, and their reusable style attributes.
const CHAR_STYLE_ATTRS: &[(&[&str], &[&str])] = &[
    (&["0"], &["font_family", "font_style", "font_version", "font_postscript", "fontAxes"]),
    (&["1"], &["size"]),
    (&["4", "5"], &["leading"]),
    (&["6"], &["h_scale"]),
    (&["7"], &["v_scale"]),
    (&["8"], &["tracking"]),
    (&["9"], &["baseline_shift"]),
    (&["10"], &["rotation"]),
    (&["11"], &["kerning", "opticalKerning"]),
    (&["12"], &["all_caps", "small_caps"]),
    (&["13"], &["position"]),
    (&["15"], &["strikethrough"]),
    (&["16"], &["underline"]),
    (open_type::KEYS, &["features"]),
    (&["35"], &["tateChuYoko", "standardVerticalRoman"]),
    (&["38"], &["language"]),
    (&["49"], &["akiLeft"]),
    (&["50"], &["akiRight"]),
    (&["53", "56"], &["fill"]),
    (&["54", "57"], &["stroke"]),
    (&["59"], &["overprint_fill"]),
    (&["60"], &["overprint_stroke"]),
    (&["61"], &["stroke_cap"]),
    (&["62"], &["stroke_join"]),
    (&["63"], &["stroke_width"]),
    (&["64"], &["stroke_miter_limit"]),
];

/// Paragraph keys interpreted by `Texts::para`, and their reusable style attributes. The direction
/// (33) turns the alignment (0) round, so it sets both.
const PARA_STYLE_ATTRS: &[(&[&str], &[&str])] = &[
    (&["0", "33"], &["justify"]),
    (&["33"], &["direction"]),
    (&["1"], &["first_line_indent"]),
    (&["2"], &["left_indent"]),
    (&["3"], &["right_indent"]),
    (&["4"], &["space_before"]),
    (&["5"], &["space_after"]),
    (&["7", "17", "18", "19", "20"], &["justification"]),
    (&["9"], &["hyphenate"]),
    (&["10", "11", "12", "13", "14", "15"], &["hyphenation"]),
    (&["21"], &["roman_hanging"]),
    (&["23"], &["bunri_kinshi"]),
    (&["24"], &["burasagari"]),
    (&["25"], &["kinsoku_type"]),
    (&["26"], &["kurikaeshi_moji_shori"]),
    (&["29"], &["composer"]),
    (&["27"], &["kinsoku", "kinsoku_set"]),
    (&["28"], &["mojikumi", "mojikumi_set"]),
    (&["30"], &["tabs"]),
];

/// The attributes of character style `c` by name, those of [`CHAR_STYLE_ATTRS`] that its JSON leaves
/// out at their defaults too, as [`ParaStyle::style_attrs`] gives a paragraph's.
fn char_attrs(c: &CharStyle) -> Option<serde_json::Map<String, serde_json::Value>> {
    use serde_json::json;
    let serde_json::Value::Object(mut attrs) = serde_json::to_value(c).ok()? else { return None };
    for (key, value) in [
        ("font_version", json!(c.font_version)),
        ("font_postscript", json!(c.font_postscript)),
        ("fontAxes", json!(c.font_axes)),
        ("leading", json!(c.leading)),
        ("kerning", json!(c.kerning)),
        ("opticalKerning", json!(c.optical_kerning)),
        ("small_caps", json!(c.small_caps)),
        ("position", json!(c.position)),
        ("tateChuYoko", json!(c.tate_chu_yoko)),
        ("standardVerticalRoman", json!(c.standard_vertical_roman)),
        ("language", json!(c.language)),
        ("akiLeft", json!(c.aki_left)),
        ("akiRight", json!(c.aki_right)),
        ("features", json!(c.features)),
        ("overprint_fill", json!(c.overprint_fill)),
        ("overprint_stroke", json!(c.overprint_stroke)),
        ("stroke_cap", json!(c.stroke_cap)),
        ("stroke_join", json!(c.stroke_join)),
        ("stroke_miter_limit", json!(c.stroke_miter_limit)),
    ] {
        attrs.insert(key.into(), value);
    }
    Some(attrs)
}

/// The attributes (key `attributes`) of the style sheet `sheet` of `sheets` and of the ones it is
/// based on, `max` sheets at most, `based_on` giving the place of the one under a sheet. Those of the
/// Normal style, the first sheet, are left out under another: type has them without the style.
fn set_by<'a>(sheet: &'a Val, sheets: &'a [Val], max: usize, attributes: &str, based_on: impl Fn(&Val) -> Option<usize>) -> Vec<&'a Val> {
    let mut set = vec![];
    let mut at = Some(sheet);
    for _ in 0..max {
        let Some(entry) = at else { break };
        set.extend(entry.get(attributes));
        at = based_on(entry).filter(|i| *i != 0).and_then(|i| sheets.get(i));
    }
    set
}

/// The weights of a stroke in the definitions that other styles are over ([`Texts::weights_under`]), each the weight in
/// the file times the own scale of the style that has it. A style over them that gives a stroke without a weight leaves it
/// to them where they give the one that type in the style has, and sets it otherwise.
#[derive(Debug, Default)]
struct WeightsUnder {
    /// That of the Normal character style.
    character: Option<f64>,
    /// That of the Normal paragraph style, or else that of the Normal character style.
    normal: Option<f64>,
    /// The places of the other paragraph sheets whose definitions set the weight though their sheets give none.
    rescaled: HashSet<usize>,
}

/// What the character attributes that a paragraph gives its type say of the weight of a stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ParaWeight {
    /// The definitions of its styles have another weight than stroked type over them, so a style with a stroke over
    /// them has to set the weight. They do where the attributes turn the stroke off without the weight 0: the style
    /// then sets that weight ([`set_char_attrs`]), but stroked type has the one that the sheets give. And they do where
    /// a style has the weight of the styles under it at its own scale ([`WeightsUnder::rescaled`]).
    Hidden,
    /// They give a weight, which a style with a stroke alone over them leaves to them.
    Given,
}

impl ParaWeight {
    /// That of the attributes `given`, the nearest first ([`Texts::para_characters`]). `None` when they say nothing of it.
    fn of(given: &[&Val]) -> Option<Self> {
        given.iter().find_map(|c| {
            let weight = c.get("63").and_then(Val::num);
            let turned_off = matches!(c.get("57"), Some(Val::Bool(false))) && weight != Some(0.0);
            if turned_off { Some(Self::Hidden) } else { weight.map(|_| Self::Given) }
        })
    }
}

/// The paragraph runs (key 5) or character runs (key 6) of the story `story`: the characters of each and its entry.
fn run_entries<'a>(story: &'a Val, key: &str) -> Option<Vec<Entry<'a>>> {
    let list = story.get("0")?.get(key).and_then(|p| p.get("0")).map(Val::list).unwrap_or_default();
    list.iter().map(|run| Some((run.get("1").and_then(Val::num)? as usize, run.get("0").and_then(|r| r.get("0"))))).collect()
}

/// Does a style whose sheets hold the character attributes `set` set the weight of a stroke beside a weight that they
/// give? It does with a stroke that it turns off, which has none, and with one whose weight the styles under it
/// don't give (`inherits_weight`). `stroked`: type in the style has a stroke.
fn adds_weight(set: &[&Val], stroked: bool, inherits_weight: bool) -> bool {
    let gives_stroke = set.iter().any(|features| features.get("54").is_some() || features.get("57").is_some());
    gives_stroke && (!stroked || !inherits_weight)
}

/// The attributes ([`CHAR_STYLE_ATTRS`]) that a style sets whose sheets hold the character attributes
/// `set`, at the values of `style`, type in the style, with its lengths scaled by `scale` on a page of
/// scale `page`. `normal`: the style is `[Normal Character Style]`. `inherits_weight`: a stroke that they
/// give without a weight has that of the styles under it; the style sets the weight otherwise, and it sets
/// none (0) beside a stroke turned off.
fn set_char_attrs(
    mut style: Style,
    set: &[&Val],
    scale: f64,
    page: f64,
    normal: bool,
    inherits_weight: bool,
    notes: &mut Vec<String>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    // The definition holds what the style and the ones it is based on set. A paint that only
    // the defaults give isn't in it, so it takes none of the file's room for paints.
    let gives = |keys: [&str; 2]| set.iter().any(|f| keys.iter().any(|k| f.get(k).is_some()));
    if !gives(["53", "56"]) {
        style.fill_paint = None;
    }
    if !gives(["54", "57"]) {
        style.stroke_paint = None;
    }
    // A run places the source pattern or gradient in its own text frame.
    // A reusable style has no source frame of its own.
    // A pattern places here when it does in a run: at the size of the page.
    let page = Affine::scale(page);
    let placed = |on: bool, paint: &Option<Arc<TypePaint>>| on && paint.as_ref().is_some_and(|p| p.is_placed(page));
    let placed_fill = placed(style.fill.is_some(), &style.fill_paint);
    let placed_stroke = placed(style.stroke.is_some(), &style.stroke_paint);
    let c = char_style(&style, scale, page, |p| !p.is_placed(page));
    let values = char_attrs(&c)?;
    let sets = |key: &str| {
        let used = match key {
            // A leading under Auto leading isn't used.
            "5" => c.leading.is_some(),
            // Files start new type at Standard in the Normal style's sheet and give each
            // run its own value: it isn't a setting of the document's Normal style.
            "35" => !normal || !c.standard_vertical_roman,
            // A number that gives no language is passed over ([`Texts::character_style`]).
            "38" => set.iter().any(|features| features.get(key).and_then(Val::num).and_then(dictionary_language).is_some()),
            // So is an overprint that isn't a Boolean.
            "59" | "60" => set.iter().any(|features| features.get(key).and_then(Val::flag).is_some()),
            // Type without a stroke has no weight from the Normal style ([`Texts::character_style`]).
            "63" => !normal || !c.stroke.is_none(),
            _ => true,
        };
        used && set.iter().any(|features| features.get(key).is_some())
    };
    // The Normal style also has Overprint Fill and those of a stroke's attributes that the document's
    // defaults give type.
    let unset = if normal { char_attrs(&CharStyle::default()) } else { None };
    let from_defaults = |keys: &[&str], fields: &[&str]| {
        let taken = keys.iter().any(|key| matches!(*key, "59" | "60" | "61" | "62" | "64"));
        taken && unset.as_ref().is_some_and(|unset| fields.iter().any(|field| values.get(*field) != unset.get(*field)))
    };
    let mut attrs = serde_json::Map::new();
    for (_, fields) in CHAR_STYLE_ATTRS.iter().filter(|(keys, fields)| keys.iter().any(|key| sets(key)) || from_defaults(keys, fields)) {
        for field in *fields {
            if (placed_fill && *field == "fill") || (placed_stroke && *field == "stroke") {
                continue;
            }
            if let Some(value) = values.get(*field) {
                attrs.insert((*field).into(), value.clone());
            }
        }
    }
    if adds_weight(set, !c.stroke.is_none(), inherits_weight)
        && let Some(width) = values.get("stroke_width")
    {
        attrs.insert("stroke_width".into(), width.clone());
    }
    if style.font_name_cut && attrs.contains_key("font_family") {
        note_once(notes, super::ai::FONT_NAMES_CUT);
    }
    Some(attrs)
}

/// Adds the warning `note` to `notes`, unless it is there already.
fn note_once(notes: &mut Vec<String>, note: &str) {
    if !notes.iter().any(|n| n == note) {
        notes.push(note.into());
    }
}

/// The place of the paragraph style sheet that `entry`, a sheet or a run, is based on (key 6).
fn based_on_para(entry: &Val) -> Option<usize> {
    entry.get("6").and_then(Val::num).filter(|i| i.is_finite() && *i >= 0.0).map(|i| i as usize)
}

/// The place of the character style sheet that `entry`, a sheet or a run, is based on: its key 5. A
/// run without attributes of its own can be that number itself.
fn based_on_char(entry: &Val) -> Option<&Val> {
    if matches!(entry, Val::Num(_)) { Some(entry) } else { entry.get("5") }
}

fn sheet_index(value: Option<&Val>, sheets: &[Val]) -> Option<usize> {
    let n = value?.num()?;
    (n >= 0.0 && n < sheets.len() as f64 && n.fract() == 0.0).then_some(n as usize)
}

/// Takes the noise of the multiplication out of the lengths among the attributes `attrs` of a text style
/// ([`round_drawn_length`]), as type that takes a scale into its lengths has them
/// ([`TextObject::take_scale`]).
pub(super) fn tidy_style_lengths(attrs: &mut serde_json::Map<String, serde_json::Value>) {
    let tidy = |v: &mut serde_json::Value| {
        if let Some(length) = v.as_f64() {
            *v = serde_json::json!(round_drawn_length(length));
        }
    };
    for key in
        ["size", "leading", "baseline_shift", "stroke_width", "left_indent", "right_indent", "first_line_indent", "space_before", "space_after"]
    {
        attrs.get_mut(key).into_iter().for_each(tidy);
    }
    attrs.get_mut("hyphenation").and_then(|options| options.get_mut("zone")).into_iter().for_each(tidy);
    let stops = attrs.get_mut("tabs").and_then(serde_json::Value::as_array_mut);
    stops.into_iter().flatten().filter_map(|stop| stop.get_mut("position")).for_each(tidy);
}

/// The own scale the text style `name` is defined at: the one `own_scales` gives it
/// ([`linked_own_scales`]), or else `unlinked`. Where `unlinked` isn't 1, the document is drawn that
/// many times as large as its data; the Normal style `normal` of the catalog `name` is in, which new
/// type starts in, is at the document's size there whatever type is in it.
fn style_scale(name: &str, normal: &str, own_scales: &HashMap<String, f64>, unlinked: f64) -> f64 {
    let starts = unlinked != 1.0 && name == normal;
    own_scales.get(name).copied().filter(|_| !starts).unwrap_or(unlinked)
}

/// Are `a` and `b`, two own scales or two weights at own scales, one but for rounding?
fn same_scale(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.max(b)
}

/// The own scale ([`Story::own_scale`]) each named text style is flattened at, for the text
/// objects the document keeps, each given with the own scale it was made at. A style whose linked
/// type shares one scale is defined at that scale so its text matches it. Where the linked type has several scales, the one the
/// most text objects have wins; a tie goes to the scale nearest 1. A style no text object links is
/// left out ([`style_scale`] says what it is defined at).
pub fn linked_own_scales<'a>(objects: impl IntoIterator<Item = (f64, &'a TextObject)>, character: bool) -> HashMap<String, f64> {
    let mut tally: HashMap<&'a str, Vec<(f64, usize)>> = HashMap::new();
    for (scale, t) in objects {
        let mut names: Vec<&'a str> = if character {
            t.runs.iter().map(|r| r.style.style_name.as_deref().unwrap_or(NORMAL_CHAR_STYLE)).collect()
        } else {
            t.para_styles().filter_map(|p| p.style_name.as_deref()).collect()
        };
        names.sort_unstable();
        names.dedup();
        for name in names {
            let seen = tally.entry(name).or_default();
            match seen.iter_mut().find(|(s, _)| same_scale(*s, scale)) {
                Some((_, n)) => *n += 1,
                None => seen.push((scale, 1)),
            }
        }
    }
    tally
        .into_iter()
        .filter_map(|(name, seen)| {
            let (scale, _) = seen.into_iter().max_by(|(a, m), (b, n)| m.cmp(n).then(b.ln().abs().total_cmp(&a.ln().abs())))?;
            Some((name.to_string(), scale))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroked_final_marker_does_not_make_filled_letters_stroked() {
        let mut story = story("Letters\r", &[], &Para::default());
        let (count, style) = &mut story.runs[0];
        *count -= 1;
        let marker = Style { fill: None, stroke: Some(Color::BLACK), stroke_width: 1.0, ..style.clone() };
        story.runs.push((1, marker));

        assert!(story.is_filled(false));
        assert!(!story.is_stroked(false));

        story.runs[0].1.stroke = Some(Color::BLACK);
        for width in [0.0, -1.0, 1.0] {
            story.runs[0].1.stroke_width = width;
            assert_eq!(story.is_stroked(false), width > 0.0, "stroke width {width}");
        }
    }

    /// Point type of white space is made where it draws something: an underline or a strikethrough on a
    /// space or a tab, or a tab in a paragraph that has a tab stop with a leader. The ends of lines and
    /// paragraphs have no line.
    #[test]
    fn white_space_with_a_line_or_a_tab_leader_draws_something() {
        let led = |leader: &str| {
            let stop = TabStop { position: 50.0, align: TabAlign::Left, leader: leader.into(), align_on: '.' };
            Para { tabs: vec![stop], ..Para::default() }
        };
        for (text, underline, strikethrough, para, draws) in [
            ("  \r", false, false, Para::default(), false),
            ("  \r", true, false, Para::default(), true),
            (" \r", false, true, Para::default(), true),
            ("\t\r", true, false, Para::default(), true),
            ("\u{a0}\u{3000}\r", false, true, Para::default(), true),
            ("\r\r", true, true, Para::default(), false),
            ("\x03\r", true, true, Para::default(), false),
            ("\u{2028}\u{2029}\r", true, true, Para::default(), false),
            ("\t\r", false, false, led("."), true),
            ("\t\r", false, false, led(" "), false),
            ("\t\r", false, false, led(""), false),
            ("  \r", false, false, led("."), false),
        ] {
            let what = format!("{text:?}, underline {underline}, strikethrough {strikethrough}, {:?}", para.tabs);
            let mut s = story(text, &[0.0], &para);
            (s.runs[0].1.underline, s.runs[0].1.strikethrough) = (underline, strikethrough);
            assert!(s.is_blank(), "{what}");
            assert_eq!((s.draws_nothing(), s.blank_point(0)), (!draws, !draws), "{what}");
            let made = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).map(|node| {
                let NodeKind::Text(t) = node.kind else { panic!("type: {what}") };
                (t.plain_text(), t.runs[0].style.underline, t.runs[0].style.strikethrough)
            });
            assert_eq!(made, draws.then(|| (text.trim_end_matches('\r').to_string(), underline, strikethrough)), "{what}");
        }

        // The style of the second run has an underline: it is on the end of the story alone, then on a space.
        let mut s = story("  \r", &[0.0], &Para::default());
        let lined = Style { underline: true, ..s.runs[0].1.clone() };
        s.runs[0].0 = 2;
        s.runs.push((1, lined));
        assert!(s.draws_nothing(), "the end of the story");
        s.runs[0].0 = 1;
        assert!(!s.draws_nothing(), "a space");
        // The first space has a fill and no underline, and the second one has a stroke and an underline.
        s.runs[1].1 = Style { fill: None, stroke: Some(Color::BLACK), stroke_width: 1.0, ..s.runs[1].1.clone() };
        assert_eq!((s.is_filled(false), s.is_stroked(false)), (false, true), "the paints of an underline");
        // The leader is in the first paragraph, and the tab in the second.
        let mut s = story("  \r\t\r", &[0.0, 15.0], &Para::default());
        s.paras[0].1 = led(".");
        assert!(s.draws_nothing(), "the other paragraph's leader");
        s.paras[1].1 = led(".");
        assert!(!s.draws_nothing(), "its own leader");
        let stroked = Style { fill: None, stroke: Some(Color::BLACK), stroke_width: 1.0, ..s.runs[0].1.clone() };
        s.runs[0].0 = 3;
        s.runs.push((2, stroked));
        assert_eq!((s.is_filled(false), s.is_stroked(false)), (false, true), "the paints of a leader");
        // A paragraph has the tab stops of the run it starts in, or of one without characters before that.
        for (text, first) in [(" \t\r", 1), ("\t\r", 0)] {
            let mut s = story(text, &[0.0], &led("."));
            s.paras[0].0 = first;
            s.paras.push((2, Para::default()));
            assert!(!s.draws_nothing(), "{text:?} with a first run of length {first}");
            let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).expect("point type with a leader");
            let NodeKind::Text(t) = node.kind else { panic!("type") };
            assert_eq!(t.para.tabs[0].leader, ".");
        }
        // A line feed ends a paragraph too: the second one has the leader and the tab.
        let mut s = story(" \n\t\r", &[0.0, 15.0], &Para::default());
        s.paras[0].0 = 2;
        s.paras.push((2, led(".")));
        assert!(!s.draws_nothing(), "the leader after a line feed");
    }

    /// Where type comes in as outlines, VectorCraft's own white space has some on the page only for the
    /// underlines and strikethroughs of horizontal type that isn't on a path, and, beside letters, for the
    /// tab leaders of type that isn't on a path. Other white space has some wherever it draws something.
    /// Only the paints of the letters and of that white space count.
    #[test]
    fn white_space_has_outlines_on_the_page_where_it_draws_something() {
        let made = |text: &str, led: bool, vertical: bool, on_path: bool| {
            let stop = TabStop { position: 50.0, align: TabAlign::Left, leader: ".".into(), align_on: '.' };
            let mut s = story(text, &[0.0], &Para { tabs: led.then_some(stop).into_iter().collect(), ..Para::default() });
            s.vertical = vertical;
            if on_path {
                let segments = vec![[0.0, 0.0, 0.0, 0.0, 30.0, 0.0, 30.0, 0.0]];
                s.frames = vec![FrameKind::OnPath { segments, start: 0.0, end: 1.0, options: PathFrame::default(), matrix: NO_MATRIX }];
            }
            s
        };
        for (what, text, underline, led, vertical, on_path, outlines) in [
            ("words in vertical type", "a\r", false, false, true, false, [true, true]),
            ("spaces", "  \r", false, false, false, false, [false, false]),
            ("underlined spaces", "  \r", true, false, false, false, [true, true]),
            ("underlined spaces in vertical type", "  \r", true, false, true, false, [false, true]),
            ("underlined spaces on a path", "  \r", true, false, false, true, [false, true]),
            ("a tab with a leader", "\t\r", false, true, false, false, [false, true]),
        ] {
            let mut s = made(text, led, vertical, on_path);
            s.runs[0].1.underline = underline;
            assert_eq!([true, false].map(|own_data| s.has_outlines(own_data)), outlines, "{what}, in VectorCraft's own data and in other data");
        }

        // White space with a fill and a stroke after a letter that has neither.
        for (what, text, vertical, on_path, painted) in [
            ("an underlined space", "A \r", false, false, [true, true]),
            ("an underlined space in vertical type", "A \r", true, false, [false, true]),
            ("an underlined space on a path", "A \r", false, true, [false, true]),
            ("a tab with a leader", "A\t\r", false, false, [true, true]),
            ("a tab with a leader in vertical type", "A\t\r", true, false, [true, true]),
            ("a tab with a leader on a path", "A\t\r", false, true, [false, true]),
        ] {
            let led = text.contains('\t');
            let mut s = made(text, led, vertical, on_path);
            let filled = s.runs[0].1.clone();
            let letter = Style { fill: None, ..filled.clone() };
            let space = Style { underline: !led, stroke: Some(Color::BLACK), stroke_width: 1.0, ..filled };
            s.runs = vec![(1, letter), (2, space)];
            let answers = [true, false].map(|own_data| (s.has_outlines(own_data), s.is_filled(own_data), s.is_stroked(own_data)));
            assert_eq!(answers, painted.map(|p| (true, p, p)), "{what}, in VectorCraft's own data and in other data");
            // The fill is on the letter instead.
            s.runs[0].1.fill = s.runs[1].1.fill.take();
            assert_eq!([true, false].map(|own_data| s.is_filled(own_data)), [true, true], "a letter with a fill beside {what}");
        }

        // An underlined space without a fill, and a tab with one in a paragraph that has a leader.
        let stop = TabStop { position: 30.0, align: TabAlign::Left, leader: "_".into(), align_on: '.' };
        let mut s = story(" \t\r", &[0.0], &Para { tabs: vec![stop], ..Para::default() });
        let (count, space) = &mut s.runs[0];
        let tab = space.clone();
        assert!(tab.fill.is_some());
        *count = 1;
        (space.underline, space.fill) = (true, None);
        s.runs.push((2, tab));
        let answers = [true, false].map(|own_data| (s.has_outlines(own_data), s.is_filled(own_data)));
        assert_eq!(answers, [(true, false), (true, true)], "in VectorCraft's own data and in other data");
    }

    #[test]
    fn normal_character_style_uses_the_scale_of_implicitly_linked_text() {
        let text = TextObject::point(Point::ZERO, "Body", CharStyle { size: 20.0, ..CharStyle::default() });
        assert_eq!(linked_own_scales([(2.0, &text)], true).get(NORMAL_CHAR_STYLE), Some(&2.0));
    }

    /// In a document drawn larger than its data, only the Normal style of a style's own catalog is at
    /// the document's size whatever type is in it: a style that has the other catalog's Normal name is
    /// at the scale of the type in it, as any other is.
    #[test]
    fn a_style_with_the_other_catalogs_normal_name_takes_its_types_scale() {
        for (normal, other) in [(NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE), (NORMAL_PARA_STYLE, NORMAL_CHAR_STYLE)] {
            let linked = HashMap::from([(normal.to_string(), 1.0), (other.to_string(), 1.0)]);
            assert_eq!(style_scale(normal, normal, &linked, 10.0), 10.0);
            assert_eq!(style_scale(other, normal, &linked, 10.0), 1.0);
            assert_eq!(style_scale(other, normal, &HashMap::new(), 10.0), 10.0);
        }
    }

    /// The lengths of a text style lose the noise of a multiplication, those of its hyphenation zone and
    /// tab stops too, and its other numbers stay as they are.
    #[test]
    fn the_lengths_of_a_scaled_text_style_have_no_noise() {
        let noisy = 1.1 * 3.0;
        assert_ne!(noisy, 3.3);
        let style = |length: f64| {
            serde_json::json!({
                "size": length, "leading": length, "baseline_shift": length, "stroke_width": length,
                "left_indent": length, "right_indent": length, "first_line_indent": length,
                "space_before": length, "space_after": length,
                "hyphenation": {"zone": length, "hyphen_limit": 3},
                "tabs": [{"position": length, "align_on": "."}, {"position": 36.0}],
                "tracking": noisy, "font_family": "Any"
            })
        };
        let mut attrs = style(noisy);
        tidy_style_lengths(attrs.as_object_mut().unwrap());
        assert_eq!(attrs, style(3.3));
    }

    /// The records of a text document's font list that name one font share the widths the file's
    /// page gives it and the face they resolve to, however many there are: 20,000 records of a font
    /// whose page gives 4,096 characters hold one copy of those widths, and resolve once. A record
    /// of another version is resolved apart.
    #[test]
    fn records_of_one_font_share_its_page_widths_and_answer() {
        let n = 20_000;
        let records = "<< /0 << /0 << /0 (Sharetest-Regular) >> >> >> ".repeat(n) + "<< /0 << /0 << /0 (Sharetest-Regular) /5 (2.0) >> >> >>";
        let doc = format!("/0 << /1 << /0 [ {records} ] >> /8 << /0 [ ] >> >>\n/1 << /1 [ ] /2 << >> >>\n");
        let data =
            format!("%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n", crate::ps::ascii85(doc.as_bytes()));
        let mut cmap = String::from("begincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n16 beginbfrange\n");
        for hi in 1..=16u32 {
            cmap.push_str(&format!("<{hi:02X}00> <{hi:02X}FF> <{hi:02X}00>\n"));
        }
        cmap.push_str("endbfrange\nendcmap\n");
        let extra = vectorcraft_testkit::pdf::first_extra(1);
        let font = format!(
            "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+Sharetest-Regular /Encoding /Identity-H /ToUnicode {extra} 0 R \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Sharetest-Regular /W [256 4351 500] >>] >> >>"
        );
        let page = vectorcraft_testkit::pdf::PdfPage { resources: font, ..vectorcraft_testkit::pdf::PdfPage::new(100.0, 100.0, "") };
        let pdf = vectorcraft_testkit::pdf::pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{cmap}endstream", cmap.len())], None);
        let widths = vectorcraft_pdf::open_pdf(&pdf, None).unwrap().page_widths();
        let shared = widths.widths("Sharetest-Regular").unwrap();
        assert_eq!(shared.len(), 4096);
        let texts = Texts::read(data.as_bytes()).unwrap().with_page_widths(&widths);
        assert_eq!(texts.fonts.len(), n + 1);
        assert!(texts.fonts.iter().all(|f| f.widths.as_ref().is_some_and(|w| Arc::ptr_eq(w, shared))));
        let first = &texts.fonts[0].font;
        assert!(texts.fonts[..n].iter().all(|f| Arc::ptr_eq(&f.font, first)));
        assert!(texts.fonts.last().is_some_and(|f| !Arc::ptr_eq(&f.font, first)), "another version resolves apart");
    }

    #[test]
    fn right_to_left_paragraphs_swap_left_and_right_alignment() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(b"/33 1").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let justify = |own: &[u8]| para_style(&texts.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), 1.0).justify;
        // Right to left from the document's defaults, or the paragraph's own.
        assert_eq!(justify(b"/0 0"), Justify::Right);
        assert_eq!(justify(b"/0 1 /33 1"), Justify::Left);
        assert_eq!(justify(b"/0 2"), Justify::Center);
        // The last line of justified type too.
        assert_eq!(justify(b"/0 3"), Justify::JustifyRight);
        assert_eq!(justify(b"/0 4"), Justify::JustifyLeft);
        // Left to right keeps them.
        assert_eq!(justify(b"/0 0 /33 0"), Justify::Left);
        assert_eq!(justify(b"/0 1 /33 0"), Justify::Right);
        assert_eq!(justify(b"/0 3 /33 0"), Justify::JustifyLeft);
        assert_eq!(justify(b"/0 4 /33 0"), Justify::JustifyRight);
    }

    /// Key 20 is Single Word Justification, its left and right each other's in a right-to-left
    /// paragraph. A value that can't be read takes the paragraph style's, and Full Justify is the default.
    #[test]
    fn a_paragraph_keeps_its_single_word_justification() {
        let texts = |normal: &str| with_para_sheets("", &[("Normal", format!("/5 << {normal} >>").as_str())], "/0 3");
        let single = |normal: &str, own: &str| {
            let run = read(format!("/5 << {own} >> /6 0").as_bytes()).unwrap();
            para_style(&texts(normal).para(Some(&run)), 1.0).justification.single_word
        };
        for (own, want) in [
            ("", SingleWordJustify::FullJustify),
            ("/20 0", SingleWordJustify::AlignLeft),
            ("/20 1", SingleWordJustify::AlignRight),
            ("/20 2", SingleWordJustify::AlignCenter),
            ("/20 6", SingleWordJustify::FullJustify),
            ("/20 0 /33 1", SingleWordJustify::AlignRight),
            ("/20 1 /33 1", SingleWordJustify::AlignLeft),
            ("/20 2 /33 1", SingleWordJustify::AlignCenter),
        ] {
            assert_eq!(single("", own), want, "{own}");
        }
        for unreadable in ["/20 7", "/20 -1", "/20 0.5", "/20 /nil"] {
            assert_eq!(single("", unreadable), SingleWordJustify::FullJustify, "{unreadable}");
            assert_eq!(single("/20 2", unreadable), SingleWordJustify::AlignCenter, "{unreadable}");
        }
        assert_eq!(single("/20 2", "/20 6"), SingleWordJustify::FullJustify);
        // The run's direction turns the style's alignment round.
        assert_eq!(single("/20 0", "/33 1"), SingleWordJustify::AlignRight);
    }

    /// Data VectorCraft wrote without its header's mark has the side of a justified paragraph's last
    /// line by the page in right-to-left paragraphs too, and paragraphs and styles keep that side.
    /// Marked data and other apps' have it by the paragraph's direction.
    #[test]
    fn unmarked_data_keeps_the_side_of_its_last_lines() {
        use Justify::{Center, JustifyLeft, JustifyRight};
        let runs = ["", "/0 4", "/33 0", "/0 2"].map(|own| format!("<< /0 << /0 << /0 () /5 << {own} >> /6 0 >> >> /1 1 >>")).join(" ");
        let document = format!(
            "/0 << /1 << /0 [ ] >> /6 << /0 [ << /0 << /0 (Normal) /5 << /0 3 /33 1 >> >> >> << /0 << /0 (Latin) /5 << /0 4 /33 0 >> /6 0 >> >> \
             << /0 << /0 (Plain) /5 << /2 1 >> /6 0 >> >> ] >> /8 << /0 [ ] >> >>\n/1 << /1 [ << /0 << /5 << /0 [ {runs} ] >> >> >> ] /2 << >> >>\n"
        );
        let own = crate::ai_editing::CREATOR_TEXT;
        let mark = format!("%{}\n", crate::ai_editing::LAST_LINES_BY_DIRECTION);
        let by_direction = ([JustifyRight, JustifyLeft, JustifyLeft, Center], JustifyRight);
        for (creator, mark, (paras, normal)) in [
            (own, "", ([JustifyLeft, JustifyRight, JustifyLeft, Center], JustifyLeft)),
            (own, mark.as_str(), by_direction),
            ("Some App 1.0", "", by_direction),
        ] {
            let data = format!(
                "%!PS-Adobe-3.0\n%%Creator: {creator}\n{mark}%%EndComments\n%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n",
                crate::ps::ascii85(document.as_bytes())
            );
            let texts = Texts::read(data.as_bytes()).unwrap();
            let runs = texts.stories[0].get("0").and_then(|s| s.get("5")).and_then(|p| p.get("0")).unwrap().list();
            let read: Vec<_> = runs.iter().map(|run| para_style(&texts.para(run.get("0").and_then(|r| r.get("0"))), 1.0).justify).collect();
            assert_eq!(read, paras, "{creator} {mark}");
            let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, creator == own, &mut vec![]);
            let defined: Vec<_> = defs.iter().map(|def| def.attrs.get("justify").cloned()).collect();
            assert_eq!(defined, [Some(serde_json::json!(normal)), Some(serde_json::json!(JustifyRight)), None], "{creator} {mark}");
        }
    }

    /// A line shift comment in the header gives its shift to each frame it names, up to what isn't an
    /// index. One whose shift can't be read gives none, and after the header there are no comments.
    #[test]
    fn line_shifts_in_the_header_go_to_the_frames_they_name() {
        use vectorcraft_doc::{FirstBaseline, LineShift, VerticalAlign};
        let shifts = |said: &str, body: &str| -> Vec<(usize, LineShift)> {
            let mark = crate::ai_editing::LINE_SHIFT;
            let data = format!("%!PS-Adobe-3.0\r%%Creator: Some App\r%{mark}{said}\r%%EndComments\r{body}");
            crate::ai_editing::line_shifts(data.as_bytes()).collect()
        };
        let first = |first: f64| LineShift { first, ..LineShift::default() };
        let whole = LineShift { first_baseline: FirstBaseline::XHeight, vertical_align: VerticalAlign::Justify, first: -0.5, last: 0.125 };
        for (said, want) in [
            (r#" {"first":0.25} 0 2"#, vec![(0, first(0.25)), (2, first(0.25))]),
            (r#" {"firstBaseline":"xHeight","verticalAlign":"justify","first":-0.5,"last":0.125} 7"#, vec![(7, whole)]),
            (r#" {"first":0.25} 1 x 2"#, vec![(1, first(0.25))]),
            (r#" {"first":1.5} 3"#, vec![(3, first(0.0))]),
            (r#" {"first":0.25}"#, vec![]),
            (r#" {"first":"0.25"} 0"#, vec![]),
            (r#" {"verticalAlign":"middle"} 0"#, vec![]),
            (r#" {"first":0.25 0"#, vec![]),
            (" 0.25 0 0", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(shifts(said, ""), want, "{said}");
        }
        let comment = format!("%{} {{\"first\":0.25}} 0\r", crate::ai_editing::LINE_SHIFT);
        assert_eq!(shifts("", &comment), vec![], "after the header");
    }

    /// A line shift comment that isn't text gives no frame a shift, and the next one still does.
    #[test]
    fn a_non_utf8_line_shift_comment_does_not_hide_the_next_one() {
        let mark = crate::ai_editing::LINE_SHIFT;
        let mut data = format!("%!PS-Adobe-3.0\r%{mark} {{\"first\":0.25}} 1 ").into_bytes();
        data.push(0xff);
        data.extend_from_slice(format!("\r%{mark} {{\"first\":-0.5}} 2\r%%EndComments\r").as_bytes());
        let shifts: Vec<_> = crate::ai_editing::line_shifts(&data).collect();
        assert_eq!(shifts, [(2, vectorcraft_doc::LineShift { first: -0.5, ..Default::default() })]);
    }

    /// Only an area frame takes the line shift of a comment that names other frames too: point type, one
    /// without options, and one that the document doesn't have.
    #[test]
    fn only_an_area_frame_takes_a_line_shift() {
        let point = "<< /0 << /0 [ 1 2 ] /2 << /0 0 >> >> >>";
        let area = "<< /0 << /1 << /0 [ 0 0 0 0 9 0 9 0 9 0 9 0 9 9 9 9 9 9 9 9 0 0 0 0 ] >> /2 << /0 1 >> >> >>";
        let bare = "<< /0 << /0 [ 1 2 ] >> >>";
        let document = format!("/0 << /1 << /0 [ ] >> /8 << /0 [ {point} {area} {bare} ] >> >>\n/1 << /1 [ ] /2 << >> >>\n");
        let data = format!(
            "%!PS-Adobe-3.0\n%%Creator: Some App\n%{} {{\"first\":0.25}} 0 1 2 7\n%%EndComments\n%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n",
            crate::ai_editing::LINE_SHIFT,
            crate::ps::ascii85(document.as_bytes())
        );
        let texts = Texts::read(data.as_bytes()).unwrap();
        let [point, area, bare, missing] = [0, 1, 2, 7].map(|i| texts.frame(i));
        assert_eq!((point, bare, missing), (Some(FrameKind::Point(NO_MATRIX)), None, None));
        let Some(FrameKind::Area(_, options, _)) = &area else { panic!("area type: {area:?}") };
        assert_eq!(options.line_shift, Some(vectorcraft_doc::LineShift { first: 0.25, ..Default::default() }));
    }

    /// A direction change can change single word alignment. Other apps' explicit settings are kept.
    #[test]
    fn a_style_that_sets_a_direction_turns_normals_single_word_alignment_round() {
        use SingleWordJustify::{AlignLeft, AlignRight};

        let options = |normal: &str, own: &str, own_data| {
            let sheets = [("Normal", format!("/5 << {normal} >>")), ("Body", format!("/5 << {own} >> /6 0"))];
            let texts = with_para_sheets("", &sheets.each_ref().map(|(name, rest)| (*name, rest.as_str())), "");
            let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, own_data, &mut vec![]);
            let body = defs.iter().find(|def| def.name == "Body").unwrap();
            body.attrs.get("justification").map(|j| serde_json::from_value::<JustificationOptions>(j.clone()).unwrap().single_word)
        };
        assert_eq!(options("/20 0", "/20 1 /33 1", true), None);
        assert_eq!(options("/20 0", "/20 1 /33 1", false), Some(AlignLeft));
        for own_data in [true, false] {
            let options = |normal, own| options(normal, own, own_data);
            assert_eq!(options("/20 0", "/33 1"), Some(AlignRight));
            assert_eq!(options("/20 0 /33 1", "/33 0"), Some(AlignLeft));
            assert_eq!(options("/20 0", "/7 1.5 /20 1 /33 1"), Some(AlignLeft));
            assert_eq!(options("/20 0 /33 1", "/33 1"), None);
            assert_eq!(options("/20 0", "/33 0"), None);
            assert_eq!(options("/20 0", "/2 3"), None);
            assert_eq!(options("/20 2", "/33 1"), None);
            assert_eq!(options("", "/33 1"), None);
            assert_eq!(options("", "/20 1"), Some(AlignRight));
        }
    }

    /// Key 7 is the paragraph's auto leading, a share of the type size; one that can't be read
    /// leaves the default, 120%.
    #[test]
    fn a_paragraph_keeps_its_auto_leading() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(b"/7 1.2").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let auto = |own: &[u8]| para_style(&texts.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), 1.0).justification.auto_leading;
        assert_eq!(auto(b""), JustificationOptions::default().auto_leading);
        assert_eq!(auto(b"/7 1.5"), 150.0);
        assert_eq!(auto(b"/7 1.15"), 115.0);
        for unreadable in [b"/7 0".as_slice(), b"/7 -1", b"/7 1e9", b"/7 /nil"] {
            assert!((auto(unreadable) - 120.0).abs() < 1e-9, "{}", String::from_utf8_lossy(unreadable));
        }
    }

    /// Keys 10 to 15 are the paragraph's hyphenation options; one that can't be read, or is out of
    /// its range, keeps the default. The zone is in points of the text document, scaled as sizes are.
    #[test]
    fn a_paragraph_keeps_its_hyphenation_options() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(b"/10 6 /11 2 /12 2 /13 0 /14 36.0 /15 true").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let options = |own: &[u8], scale: f64| para_style(&texts.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), scale).hyphenation;
        let want = HyphenationOptions { words_longer_than: 6, after_first: 2, before_last: 2, hyphen_limit: 0, zone: 36.0, capitalized: true };
        assert_eq!(options(b"", 1.0), want);
        assert_eq!(
            options(b"/10 8 /13 3 /15 false", 0.5),
            HyphenationOptions { words_longer_than: 8, hyphen_limit: 3, zone: 18.0, capitalized: false, ..want.clone() }
        );
        let d = HyphenationOptions::default();
        let bare = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let own = |own: &[u8]| para_style(&bare.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), 1.0).hyphenation;
        assert_eq!(own(b""), d);
        assert_eq!(own(b"/10 0 /11 99 /12 2.5 /13 -1 /14 -3 /15 1"), d);
    }

    /// The document's Kinsoku sets are known by their names, in order: the predefined Hard and
    /// Soft sets, in either string form, and any other set as one VectorCraft doesn't have.
    #[test]
    fn the_documents_kinsoku_sets_are_known_by_name() {
        let utf16: Vec<u8> = b"(\xfe\xff".iter().copied().chain(KINSOKU_SOFT.bytes().flat_map(|c| [0, c])).chain(*b")").collect();
        let doc = read(
            &[
                b"/0 << /4 << /0 [ << /0 << /0 (PhotoshopKinsokuHard) /5 << /4 1 >> >> >> << /0 << /0 ".as_slice(),
                &utf16,
                b" >> >> << /0 << /0 (My Set) >> >> << /0 << >> >> ] >> >>",
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(kinsoku_sets(&doc), [Some(Kinsoku::Hard), Some(Kinsoku::Soft), None, None]);
        assert_eq!(kinsoku_sets(&read(b"/0 << >>").unwrap()), []);
        // Newer files name the predefined sets Hard and Soft; Soft_v2 is a set VectorCraft doesn't have.
        let short = read(b"/0 << /4 << /0 [ << /0 << /0 (Hard) >> >> << /0 << /0 (Soft) >> >> << /0 << /0 (Soft_v2) >> >> ] >> >>").unwrap();
        assert_eq!(kinsoku_sets(&short), [Some(Kinsoku::Hard), Some(Kinsoku::Soft), None]);

        // A document can have more sets than styles are read.
        let custom = "<< /0 << /0 (My Set) >> >> ".repeat(MAX_SHEETS);
        let many = read(format!("/0 << /4 << /0 [ {custom} << /0 << /0 (Hard) >> >> ] >> >>").as_bytes()).unwrap();
        assert_eq!(kinsoku_sets(&many).last(), Some(&Some(Kinsoku::Hard)));
    }

    /// The document's Mojikumi sets (key 3 of its resources) are known by their names, in order:
    /// the predefined sets VectorCraft has, and any other set as one it doesn't have.
    #[test]
    fn the_documents_mojikumi_sets_are_known_by_name() {
        let doc = read(
            b"/0 << /3 << /0 [ << /0 << /0 (YakumonoHankaku) >> >> << /0 << /0 (GyomatsuYakumonoHankaku) >> >> \
              << /0 << /0 (GyomatsuYakumonoZenkaku) >> >> << /0 << /0 (YakumonoZenkaku) >> >> \
              << /0 << /0 (GyomatsuYakumonoZenkakuOrHankaku) >> >> << /0 << /0 (TsumeGumi) >> >> << /0 << /0 (BetaGumi) >> >> \
              << /0 << /0 (Editorial) >> >> << /0 << >> >> ] >> >>",
        )
        .unwrap();
        assert_eq!(
            mojikumi_sets(&doc),
            [
                Some(Mojikumi::YakumonoHankaku),
                Some(Mojikumi::GyomatsuYakumonoHankaku),
                Some(Mojikumi::GyomatsuYakumonoZenkaku),
                Some(Mojikumi::YakumonoZenkaku),
                Some(Mojikumi::GyomatsuYakumonoZenkakuOrHankaku),
                Some(Mojikumi::TsumeGumi),
                Some(Mojikumi::BetaGumi),
                None,
                None
            ]
        );
        assert_eq!(mojikumi_sets(&read(b"/0 << >>").unwrap()), []);
    }

    /// Key 28 is the paragraph's Mojikumi set: `/nil` for None, else the index of one of the
    /// document's sets. A value that can't be read, and a set VectorCraft doesn't have, take the
    /// paragraph style's, or else the document's; the story warns of a set it doesn't have.
    #[test]
    fn a_paragraph_keeps_its_mojikumi_set() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            // The document's default is the second set, as a user's file has it.
            para_defaults: read(b"/28 1").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            // The second paragraph style has YakumonoZenkaku.
            para_sheets: vec![read(b"/5 << >>").unwrap(), read(b"/5 << /28 2 >>").unwrap()],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![Some(Mojikumi::YakumonoHankaku), Some(Mojikumi::GyomatsuYakumonoHankaku), Some(Mojikumi::YakumonoZenkaku), None],
            scripts: Scripts::default(),
        };
        let para = |run: &[u8]| texts.para(Some(&read(run).unwrap()));
        let set = |run: &[u8]| para_style(&para(run), 1.0).mojikumi;
        assert_eq!(set(b"/5 << >>"), Mojikumi::GyomatsuYakumonoHankaku);
        assert_eq!(set(b"/5 << /28 0 >>"), Mojikumi::YakumonoHankaku);
        assert_eq!(set(b"/5 << /28 /nil >>"), Mojikumi::None);
        assert_eq!(set(b"/5 << >> /6 1"), Mojikumi::YakumonoZenkaku);
        // A set VectorCraft doesn't have takes the paragraph style's, and the paragraph says so.
        assert_eq!(set(b"/5 << /28 3 >> /6 1"), Mojikumi::YakumonoZenkaku);
        assert!(para(b"/5 << /28 3 >>").mojikumi_custom);
        assert!(!para(b"/5 << /28 /nil >>").mojikumi_custom && !para(b"/5 << >>").mojikumi_custom);
        assert!(story("「あ」\r", &[0.0], &para(b"/5 << /28 3 >>")).mojikumi_sets_left_out());
        assert!(!story("「あ」\r", &[0.0], &para(b"/5 << /28 0 >>")).mojikumi_sets_left_out());
        for unreadable in [b"/5 << /28 4 >>".as_slice(), b"/5 << /28 -1 >>", b"/5 << /28 0.5 >>", b"/5 << /28 (YakumonoHankaku) >>"] {
            assert_eq!(set(unreadable), Mojikumi::GyomatsuYakumonoHankaku, "{}", String::from_utf8_lossy(unreadable));
            assert!(!para(unreadable).mojikumi_custom, "{}", String::from_utf8_lossy(unreadable));
        }
        // Without the key, VectorCraft's default.
        let bare = Texts { para_defaults: Val::Dict(BTreeMap::new()), para_sheets: vec![], ..texts };
        assert_eq!(para_style(&bare.para(Some(&read(b"/5 << >>").unwrap())), 1.0).mojikumi, ParaStyle::default().mojikumi);
    }

    /// The text settings' proportions are read in percent, kept to the ranges Document Setup takes;
    /// a key that is missing or not a number keeps Document Setup's default.
    #[test]
    fn the_documents_type_proportions_are_kept_in_range() {
        let scripts = |s: &[u8]| Scripts::read(Some(&read(s).unwrap()));
        let d = Scripts::default();
        assert_eq!(Scripts::read(None), d);
        let got = scripts(b"/3 0.583 /4 9.0 /5 (x) /6 -9.0 /7 0.0");
        assert_eq!((got.superscript.size, got.superscript.position), (58.3, 500.0));
        assert_eq!((got.subscript.size, got.subscript.position), (d.subscript.size, -500.0));
        assert_eq!(got.small_caps, 1.0);
        let mut setup = DocSetup::default();
        got.apply(&mut setup);
        assert_eq!((setup.superscript, setup.subscript, setup.small_caps_size), (got.superscript, got.subscript, got.small_caps));
    }

    /// Keys 23 to 27 are the paragraph's East Asian settings: Bunri-Kinshi (23), Burasagari (24:
    /// 0 None, 1 Regular, 2 Force), Kinsoku Shori Type (25: 0 Push In First, 1 Push Out First, 2
    /// Push Out Only) and the Kinsoku set (27: `/nil` for None, else the index of one of the
    /// document's sets). A value that can't be read, and a set VectorCraft doesn't have, take the
    /// paragraph style's, or else the document's.
    #[test]
    fn a_paragraph_keeps_its_east_asian_settings() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(b"/27 0 /25 2 /24 0 /23 false").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            // [Normal Paragraph Style] has the Soft set; the second style has Force burasagari.
            para_sheets: vec![read(b"/5 << /27 1 >>").unwrap(), read(b"/5 << /24 2 /23 true >>").unwrap()],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![Some(Kinsoku::Hard), Some(Kinsoku::Soft), None],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let para = |run: &[u8]| texts.para(Some(&read(run).unwrap()));
        let settings = |run: &[u8]| {
            let p = para_style(&para(run), 1.0);
            (p.kinsoku, p.kinsoku_type, p.burasagari, p.bunri_kinshi)
        };
        let normal = (Kinsoku::Soft, KinsokuShoriType::PushOutOnly, Burasagari::None, false);
        assert_eq!(settings(b"/5 << >>"), normal);
        assert_eq!(settings(b"/5 << /27 /nil /25 0 /24 1 /23 true >>"), (Kinsoku::None, KinsokuShoriType::PushInFirst, Burasagari::Standard, true));
        assert_eq!(settings(b"/5 << /27 0 /25 1 /24 2 >>"), (Kinsoku::Hard, KinsokuShoriType::PushOutFirst, Burasagari::Forced, false));
        // The paragraph style it is based on (key 6), then [Normal Paragraph Style].
        assert_eq!(settings(b"/5 << >> /6 1"), (Kinsoku::Soft, KinsokuShoriType::PushOutOnly, Burasagari::Forced, true));
        assert_eq!(settings(b"/5 << /23 false >> /6 1"), (Kinsoku::Soft, KinsokuShoriType::PushOutOnly, Burasagari::Forced, false));
        // A set VectorCraft doesn't have takes the paragraph style's, and the paragraph says so.
        assert_eq!(settings(b"/5 << /27 2 >>"), normal);
        assert!(para(b"/5 << /27 2 >>").kinsoku_custom);
        assert!(!para(b"/5 << /27 0 >>").kinsoku_custom && !para(b"/5 << >>").kinsoku_custom);
        // The story warns of it (the importer's warning).
        assert!(story("あ\r", &[0.0], &para(b"/5 << /27 2 >>")).kinsoku_sets_left_out());
        assert!(!story("あ\r", &[0.0], &para(b"/5 << /27 1 >>")).kinsoku_sets_left_out());
        for unreadable in [
            b"/5 << /27 3 >>".as_slice(),
            b"/5 << /27 -1 >>",
            b"/5 << /27 0.5 >>",
            b"/5 << /27 (PhotoshopKinsokuHard) >>",
            b"/5 << /27 /Hard >>",
            b"/5 << /25 3 >>",
            b"/5 << /25 1.5 >>",
            b"/5 << /25 -1 >>",
            b"/5 << /24 /nil >>",
            b"/5 << /24 true >>",
            b"/5 << /23 1 >>",
            b"/5 << /23 /nil >>",
        ] {
            assert_eq!(settings(unreadable), normal, "{}", String::from_utf8_lossy(unreadable));
            assert!(!para(unreadable).kinsoku_custom, "{}", String::from_utf8_lossy(unreadable));
        }
        // Without any of the keys, VectorCraft's defaults.
        let bare = Texts { para_defaults: Val::Dict(BTreeMap::new()), para_sheets: vec![], kinsoku_sets: vec![], ..texts };
        let p = para_style(&bare.para(Some(&read(b"/5 << >>").unwrap())), 1.0);
        let d = ParaStyle::default();
        assert_eq!((p.kinsoku, p.kinsoku_type, p.burasagari, p.bunri_kinshi), (d.kinsoku, d.kinsoku_type, d.burasagari, d.bunri_kinshi));
    }

    /// Key 21 is Roman Hanging Punctuation, key 26 Kurikaeshi Moji Shori and key 29 the Every-line
    /// Composer, or the Single-line Composer when false: the paragraph's own, else those of its style,
    /// Normal and the document. The styles come with them. Without the keys, and with values that
    /// can't be read, VectorCraft's defaults.
    #[test]
    fn a_paragraph_keeps_its_hanging_repeat_and_composer_settings() {
        use serde_json::json;
        let sheets = [("Normal", "/5 << >>"), ("Quote", "/5 << /21 true /29 true >> /6 0")];
        let texts = with_para_sheets("", &sheets, "/21 false /26 false /29 false");
        let settings = |texts: &Texts, run: &str| {
            let p = para_style(&texts.para(Some(&read(run.as_bytes()).unwrap())), 1.0);
            (p.roman_hanging, p.kurikaeshi_moji_shori, p.composer)
        };
        for (run, want) in [
            ("/5 << >> /6 0", (false, false, Composer::SingleLine)),
            ("/5 << /21 true /26 true /29 true >> /6 0", (true, true, Composer::EveryLine)),
            ("/5 << >> /6 1", (true, false, Composer::EveryLine)),
            ("/5 << /21 false /29 false >> /6 1", (false, false, Composer::SingleLine)),
            ("/5 << /21 1 /26 /nil /29 0 >> /6 1", (true, false, Composer::EveryLine)),
        ] {
            assert_eq!(settings(&texts, run), want, "{run}");
        }
        let bare = with_para_sheets("", &[("Normal", "/5 << >>")], "/0 0");
        assert_eq!(settings(&bare, "/5 << >> /6 0"), (false, false, Composer::EveryLine));
        let styles = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
        let quote = styles.iter().find(|s| s.name == "Quote").unwrap();
        assert_eq!((&quote.attrs["roman_hanging"], &quote.attrs["composer"]), (&json!(true), &json!("everyLine")));
        assert!(!quote.attrs.contains_key("kurikaeshi_moji_shori"));
    }

    /// Key 30 holds the paragraph's tab stops: their positions (key 0), sorted, and alignments (key
    /// 1: 0 left, 1 center, 2 right, 3 decimal), scaled as sizes are. A stop that can't be read is
    /// left out. A user's price list keeps a right stop at 269.29 and a left one at 272.13.
    #[test]
    fn a_paragraph_keeps_its_tab_stops() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let tabs = |own: &[u8], scale: f64| {
            para_style(&texts.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), scale)
                .tabs
                .iter()
                .map(|t| (t.position, t.align))
                .collect::<Vec<_>>()
        };
        assert_eq!(tabs(b"", 1.0), []);
        assert_eq!(
            tabs(b"/30 << /0 [ << /0 272.12598 /1 0 >> << /0 269.29135 /1 2 >> ] >>", 1.0),
            [(269.29135, TabAlign::Right), (272.12598, TabAlign::Left)]
        );
        assert_eq!(
            tabs(b"/30 << /0 [ << /0 10 /1 1 >> << /0 20 /1 3 >> << /0 30 >> ] >>", 0.5),
            [(5.0, TabAlign::Center), (10.0, TabAlign::Decimal), (15.0, TabAlign::Left)]
        );
        // Past MAX_TABS stops, the rest are left out, and the paragraph says so (the story's warning).
        let many = |n: usize| {
            let stops: String = (0..n).map(|i| format!("<< /0 {i} >> ")).collect();
            texts.para(Some(&read(format!("/5 << /30 << /0 [ {stops}] >> >>").as_bytes()).unwrap()))
        };
        let p = many(MAX_TABS + 6);
        assert!(p.tabs_truncated && p.tabs.len() == MAX_TABS);
        let p = many(MAX_TABS);
        assert!(!p.tabs_truncated && p.tabs.len() == MAX_TABS);
        // Unreadable: a position out of range or not a number, an unknown alignment.
        assert_eq!(
            tabs(b"/30 << /0 [ << /0 -1 >> << /0 1e9 >> << /0 /nil >> << /0 5 /1 7 >> << /0 6 /1 /x >> << /0 7 /1 2 >> ] >>", 1.0),
            [(7.0, TabAlign::Right)]
        );
        // Key 2 is a stop's leader, at most eight characters without control characters, and key 3
        // the character a decimal stop aligns on, the first of its text. Neither is read from
        // another kind of value. A leader cut to eight characters is part of the story's warning.
        let marks = |own: &str| {
            let stops = format!("/5 << /30 << /0 [ << /0 5 /1 3 {own} >> ] >> >>");
            let p = texts.para(Some(&read(stops.as_bytes()).unwrap()));
            let tabs = para_style(&p, 1.0).tabs;
            (tabs.into_iter().map(|t| (t.leader, t.align_on)).collect::<Vec<_>>(), p.tabs_truncated)
        };
        for (own, leader, align_on, cut) in [
            ("", "", '.', false),
            ("/2 (. ) /3 (,)", ". ", ',', false),
            ("/2 (12345678)", "12345678", '.', false),
            ("/2 (123456789) /3 (;:)", "12345678", ';', true),
            ("/2 (\\001.) /3 (\\t)", ".", '.', false),
            ("/2 7 /3 /x", "", '.', false),
            ("/2 () /3 ()", "", '.', false),
        ] {
            assert_eq!(marks(own), (vec![(leader.to_string(), align_on)], cut), "{own}");
        }
    }

    #[test]
    fn named_paragraph_sheets_keep_names_associations_overrides_and_flattened_parents() {
        let para_sheets = vec![
            read(b"/0 (Normal, localized) /5 << /2 1 >>").unwrap(),
            read(b"/0 (Heading) /5 << /1 2 >> /6 2").unwrap(),
            read(b"/0 (Parent) /5 << /2 8 /30 << /0 [ << /0 10 >> ] >> >> /6 3").unwrap(),
            read(b"/0 (Cycle) /5 << /5 3 >> /6 2").unwrap(),
        ];
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: para_sheets.clone(),
            para_style_names: style_names(&para_sheets, NORMAL_PARA_STYLE),
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let style = |run: &[u8]| para_style(&texts.para(Some(&read(run).unwrap())), 1.0);
        let effective = style(b"/5 << /2 19 >> /6 1");
        assert_eq!(effective.style_name.as_deref(), Some("Heading"));
        assert_eq!((effective.left_indent, effective.first_line_indent, effective.space_after), (19.0, 2.0, 3.0));
        assert_eq!(style(b"/5 << >> /6 0").style_name, None);
        assert_eq!(style(b"/5 << /2 19 >>").style_name, None);

        let mut notes = vec![];
        let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
        let heading = defs.iter().find(|def| def.name == "Heading").unwrap();
        assert_eq!(heading.attrs.get("left_indent"), Some(&serde_json::json!(8.0)));
        assert_eq!(heading.attrs.get("first_line_indent"), Some(&serde_json::json!(2.0)));
        assert_eq!(heading.attrs.get("space_after"), Some(&serde_json::json!(3.0)));
        assert_eq!(heading.attrs.len(), 4, "the tabs too, and none its sheet and those under it don't set: {:?}", heading.attrs);
        assert_eq!(defs.first().map(|def| def.name.as_str()), Some(NORMAL_PARA_STYLE));
        assert_eq!(defs.len(), 4);

        let mut texts = texts;
        texts.bound_named_paragraph_tabs(1);
        let names: Vec<_> =
            texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut notes).into_iter().map(|def| def.name).collect();
        assert_eq!(names, [NORMAL_PARA_STYLE, "Heading"]);
        assert_eq!(notes, [PARA_STYLES_LEFT_OUT]);
        let parent = texts.para(Some(&read(b"/5 << >> /6 2").unwrap()));
        assert!(parent.style_name.is_none());
        assert_eq!(parent.tabs.len(), 1);
    }

    /// Texts with the character sheet `normal` alone, the paragraph sheets `sheets` (each its name
    /// and its other keys, Normal's first) and the document's paragraph defaults `defaults`.
    fn with_para_sheets(normal: &str, sheets: &[(&str, &str)], defaults: &str) -> Texts {
        let para_sheets: Vec<Val> = sheets.iter().map(|(name, rest)| read(format!("/0 ({name}) {rest}").as_bytes()).unwrap()).collect();
        let mut texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(defaults.as_bytes()).unwrap(),
            char_sheets: vec![read(format!("/0 (Normal) /6 << {normal} >>").as_bytes()).unwrap()],
            char_style_names: vec![Some(NORMAL_CHAR_STYLE.to_string())],
            para_style_names: style_names(&para_sheets, NORMAL_PARA_STYLE),
            para_sheets,
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        texts.leave_out_default_characters();
        texts
    }

    /// The tab stops, and the Kinsoku and Mojikumi sets, that paragraph styles lose have their warnings,
    /// each once, including for the Normal style and styles that no text uses.
    #[test]
    fn paragraph_styles_without_text_name_what_they_lose() {
        let led = |leader: &str| format!("/30 << /0 [ << /0 5 /2 ({leader}) >> ] >>");
        let (long, sets) = (led("123456789"), "/27 0 /28 0");
        for (normal, body, lead, want) in [
            (String::new(), led("12345678"), String::new(), vec![]),
            (String::new(), long.clone(), String::new(), vec![TABS_LEFT_OUT]),
            (String::new(), long.clone(), long.clone(), vec![TABS_LEFT_OUT]),
            (long.clone(), String::new(), String::new(), vec![TABS_LEFT_OUT]),
            (String::new(), String::new(), "/27 0".to_string(), vec![KINSOKU_SETS_LEFT_OUT]),
            (String::new(), String::new(), "/28 0".to_string(), vec![MOJIKUMI_SETS_LEFT_OUT]),
            (String::new(), format!("{sets} {long}"), String::new(), vec![TABS_LEFT_OUT, KINSOKU_SETS_LEFT_OUT, MOJIKUMI_SETS_LEFT_OUT]),
            (sets.to_string(), "/2 3".to_string(), String::new(), vec![KINSOKU_SETS_LEFT_OUT, MOJIKUMI_SETS_LEFT_OUT]),
        ] {
            let what = format!("Normal {normal}, Body {body}, Lead {lead}");
            let normal = format!("/5 << {normal} >>");
            let body = format!("/5 << {body} >> /6 0");
            let lead = format!("/5 << {lead} >> /6 1");
            let sheets = [("Normal", normal.as_str()), ("Body", body.as_str()), ("Lead", lead.as_str())];
            let mut texts = with_para_sheets("", &sheets, "");
            // The document's first sets are its own.
            (texts.kinsoku_sets, texts.mojikumi_sets) = (vec![None], vec![None]);
            let mut notes = vec![];
            let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut notes);
            let names: Vec<_> = defs.into_iter().map(|def| def.name).collect();
            assert_eq!(names, [NORMAL_PARA_STYLE, "Body", "Lead"], "{what}");
            assert_eq!(notes, want, "{what}");
        }
    }

    /// A paragraph sheet gives type Overprint Fill (key 59), on or off. The Normal style's goes with its
    /// fill: both are left out where both are the document's, whose overprint is off where it isn't set.
    /// An overprint that isn't a Boolean counts as not set, also that of a stroke (key 60).
    #[test]
    fn paragraph_sheets_give_overprint_fill() {
        use serde_json::json;
        let fill = |r: f64| format!("/53 << /0 << /0 1 /1 [ 1.0 {r:.1} 0.0 0.0 ] >> >> /56 true");
        let (red, dark) = (fill(1.0), fill(0.5));
        let line = "/54 << /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >> /57 true";
        let color = json!(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        for (normal, defaults, given) in [
            (String::new(), "/38 0".to_string(), json!({})),
            ("/59 true".to_string(), "/38 0".to_string(), json!({"overprint_fill": true})),
            (format!("{red} /59 false"), format!("{red} /59 false"), json!({})),
            (format!("{red} /59 true"), format!("{red} /59 false"), json!({"fill": color, "overprint_fill": true})),
            (format!("{red} /59 false"), format!("{dark} /59 false"), json!({"fill": color, "overprint_fill": false})),
            (format!("{red} /59 (off)"), format!("{red} /59 false"), json!({})),
            (format!("{red} /59 (off)"), format!("{dark} /59 false"), json!({"fill": color})),
            (format!("{red} /59 false"), red.clone(), json!({})),
            (format!("{line} /60 (off)"), format!("{line} /60 false"), json!({})),
            (format!("{line} /60 false"), line.to_string(), json!({})),
        ] {
            let under = format!("/5 << /32 << {normal} >> >>");
            let sheets = [("Normal", under.as_str()), ("On", "/5 << /32 << /59 true >> >> /6 0"), ("Off", "/5 << /32 << /59 false >> >> /6 0")];
            let texts = with_para_sheets("", &sheets, &format!("/32 << {defaults} >>"));
            let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            let attrs: Vec<_> = defs.iter().map(|def| (def.name.as_str(), json!(def.char_attrs))).collect();
            let (on, off) = (json!({"overprint_fill": true}), json!({"overprint_fill": false}));
            assert_eq!(attrs, [(NORMAL_PARA_STYLE, given), ("On", on), ("Off", off)], "{normal}, over {defaults}");
        }
    }

    /// A paragraph sheet gives the character attributes of its key 32 and of the sheets it is based
    /// on, none of Normal's, and Normal gives those that the document's defaults don't have. A key 32
    /// that is no dictionary, or is empty, gives none, and the paragraph attributes beside it are read.
    #[test]
    fn paragraph_sheets_give_the_character_attributes_that_they_set() {
        use serde_json::json;
        let sheets = [
            ("Normal", "/5 << /32 << /38 0 /8 20 >> >>"),
            ("Body", "/5 << /2 3 /32 << /1 9 /4 false /5 11 >> >> /6 0"),
            ("Lead", "/5 << /32 << /1 15 /35 1 >> >> /6 1"),
            ("Outlined", "/5 << /32 << /57 true /54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.5 0.5 0.0 ] >> >> >> >> /6 0"),
            ("Plain", "/5 << /2 3 >> /6 0"),
            ("Number", "/5 << /2 3 /32 7 >> /6 0"),
            ("List", "/5 << /2 3 /32 [ << /1 9 >> ] >> /6 0"),
            ("Empty", "/5 << /2 3 /32 << >> >> /6 0"),
        ];
        let texts = with_para_sheets("/1 14 /38 4 /61 1", &sheets, "/32 << /38 0 >>");
        let defs = texts.paragraph_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
        let red = json!(Paint::solid(Color::cmyk(0.0, 0.5, 0.5, 0.0)));
        let given: Vec<_> = defs.iter().map(|def| (def.name.as_str(), json!(def.char_attrs))).collect();
        assert_eq!(
            given,
            [
                (NORMAL_PARA_STYLE, json!({"tracking": 20.0})),
                ("Body", json!({"size": 18.0, "leading": 22.0})),
                ("Lead", json!({"size": 30.0, "leading": 22.0, "tateChuYoko": false, "standardVerticalRoman": true})),
                // Without the cap that Normal's sheet gives type.
                ("Outlined", json!({"stroke": red, "stroke_width": 2.0})),
                ("Plain", json!({})),
                ("Number", json!({})),
                ("List", json!({})),
                ("Empty", json!({})),
            ]
        );
        for def in &defs[4..] {
            assert_eq!(json!(def.attrs), json!({"left_indent": 6.0}), "{}", def.name);
        }
        // In VectorCraft's own data the weight is that of the styles under it.
        let own_defs = texts.paragraph_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, true, &mut vec![]);
        assert_eq!((own_defs[3].name.as_str(), json!(own_defs[3].char_attrs)), ("Outlined", json!({"stroke": red})));

        let sheets = [("Normal", "/5 << /32 << /4 false /5 20 /38 0 >> >>")];
        let texts = with_para_sheets("/1 14 /4 true", &sheets, "/32 << /4 false /5 12 /38 0 >>");
        let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
        assert_eq!(json!(defs[0].char_attrs), json!({"leading": 20.0}));

        let sheets = [("Normal", "/5 << /32 << /19 false /23 true >> >>")];
        let texts = with_para_sheets("/19 true", &sheets, "/32 << /19 false >>");
        let defs = texts.paragraph_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
        assert_eq!(json!(defs[0].char_attrs), json!({"features": ["frac"]}));
        let normal = Val::Num(0.0);
        let runs = texts.char_runs(&[(4, None)], &[(4, Some(&normal))], 4);
        assert_eq!(char_style(&runs[0].1, 1.0, Affine::IDENTITY).features, ["frac"]);
    }

    /// A run has the attributes its paragraph gives where neither it nor its named character sheet
    /// has its own, over those of the Normal character sheet, and it is divided where its paragraphs
    /// give others. The language that the document's defaults give Normal leaves the type's.
    #[test]
    fn a_run_takes_the_character_attributes_of_its_paragraphs() {
        let sheets = [
            ("Normal", "/5 << /32 << /38 0 >> >>"),
            ("Body", "/5 << /32 << /1 9 /8 5 >> >> /6 0"),
            // Based on Body.
            ("Lead", "/5 << /32 << /1 15 >> >> /6 1"),
        ];
        let mut texts = with_para_sheets("/1 14 /10 30 /38 4", &sheets, "/32 << /38 0 >>");
        texts.char_sheets.push(read(b"/0 (Wide) /5 0 /6 << /8 80 >>").unwrap());
        texts.char_style_names.push(Some("Wide".to_string()));
        let entries = |runs: &[(usize, &str)]| -> Vec<(usize, Val)> { runs.iter().map(|(n, run)| (*n, read(run.as_bytes()).unwrap())).collect() };
        fn borrowed(runs: &[(usize, Val)]) -> Vec<Entry<'_>> {
            runs.iter().map(|(n, run)| (*n, Some(run))).collect()
        }
        let paras = entries(&[
            (4, "/5 << >> /6 1"),
            (3, "/5 << /2 1 >> /6 1"),
            (5, "/5 << >> /6 2"),
            // Attributes of its own.
            (2, "/5 << /32 << /1 7 >> >> /6 0"),
            (3, "/5 << >> /6 0"),
        ]);
        let runs = entries(&[(2, "/6 << >> /5 0"), (3, "/6 << >> /5 1"), (3, "/6 << /1 20 >>"), (20, "/6 << >> /5 0")]);
        let read_runs = texts.char_runs(&borrowed(&runs), &borrowed(&paras), 28);
        let got: Vec<_> = read_runs.iter().map(|(n, s)| (*n, s.size, s.tracking)).collect();
        let want = [(2, 9.0, 5.0), (3, 9.0, 80.0), (2, 20.0, 5.0), (1, 20.0, 5.0), (4, 15.0, 5.0), (2, 7.0, 0.0), (14, 14.0, 0.0)];
        assert_eq!(got, want);
        for (n, style) in &read_runs {
            assert_eq!((style.rotation, style.language), (30.0, Some("de")), "{n}");
        }
        // The last run of a list that ends before the text takes the rest of it, in its paragraphs.
        let short = texts.char_runs(&borrowed(&runs[..1]), &borrowed(&paras), 17);
        let sizes: Vec<_> = short.iter().map(|(n, s)| (*n, s.size)).collect();
        assert_eq!(sizes, [(2, 9.0), (5, 9.0), (5, 15.0), (2, 7.0), (3, 14.0)]);
        let runs_past_paras = entries(&[(10, "/6 << >> /5 0")]);
        let past_paras = texts.char_runs(&borrowed(&runs_past_paras), &borrowed(&paras[..1]), 10);
        assert_eq!(past_paras.iter().map(|(n, s)| (*n, s.size)).collect::<Vec<_>>(), [(4, 9.0), (6, 14.0)]);
        let long = entries(&[(1000, "/6 << >> /5 0")]);
        let clipped = texts.char_runs(&borrowed(&long), &borrowed(&paras), 8);
        assert_eq!(clipped.iter().map(|(n, s)| (*n, s.size)).collect::<Vec<_>>(), [(7, 9.0), (1, 15.0)]);
        let empty = texts.char_runs(&borrowed(&long), &borrowed(&paras), 0);
        assert_eq!(empty.iter().map(|(n, s)| (*n, s.size)).collect::<Vec<_>>(), [(0, 9.0)]);
        // Without attributes of the paragraphs, the runs stay as they are.
        let normal = entries(&[(4, "/5 << >> /6 0"), (30, "/5 << /2 1 >> /6 0")]);
        let whole = texts.char_runs(&borrowed(&runs), &borrowed(&normal), 28);
        assert_eq!(whole.iter().map(|(n, s)| (*n, s.size)).collect::<Vec<_>>(), [(2, 14.0), (3, 14.0), (3, 20.0), (20, 14.0)]);
    }

    /// A run that is only the number of a character sheet has the attributes of that sheet and of the
    /// ones under it, and links to its style. The number of the Normal sheet, and one past the
    /// sheets, give what the paragraph does.
    #[test]
    fn a_run_given_as_a_number_is_in_that_character_style() {
        let mut texts = with_para_sheets("/1 14 /10 30", &[("Normal", "/5 << >>"), ("Body", "/5 << /32 << /1 9 /8 5 >> >> /6 0")], "");
        for (name, rest) in [("Wide", "/5 0 /6 << /8 80 >>"), ("Wider", "/5 1 /6 << /1 20 /16 1 >>")] {
            texts.char_sheets.push(read(format!("/0 ({name}) {rest}").as_bytes()).unwrap());
            texts.char_style_names.push(Some(name.to_string()));
        }
        let body = Val::Num(1.0);
        for (sheet, name, size, tracking, underline) in [
            (2.0, Some("Wider"), 20.0, 80.0, true),
            (1.0, Some("Wide"), 9.0, 80.0, false),
            (0.0, None, 9.0, 5.0, false),
            (7.0, None, 9.0, 5.0, false),
        ] {
            let run = Val::Num(sheet);
            let read_runs = texts.char_runs(&[(4, Some(&run))], &[(4, Some(&body))], 4);
            let got: Vec<_> = read_runs.iter().map(|(n, s)| (*n, s.style_name.as_deref(), s.size, s.tracking, s.underline, s.rotation)).collect();
            assert_eq!(got, [(4, name, size, tracking, underline, 30.0)], "{sheet}");
        }
    }

    /// A character style sheet gives the attributes of the keys it and the sheets it is based on
    /// hold, at the values type in the style has, and none of the Normal style's. A leading under
    /// Auto leading, and the Standard baseline direction of the Normal sheet are not attributes of
    /// the style. A stroke's attributes are without a stroke too, but for a weight beside a stroke
    /// turned off. A value that can't be read is the one type with it has, but a language or an overprint
    /// that can't be read isn't set.
    #[test]
    fn character_sheets_give_the_attributes_that_they_set() {
        use serde_json::json;
        let stroke = "/57 true /54 << /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >>";
        let red = json!(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let defs_in = |own_data: bool, normal: &str, sheets: &[(&str, String)]| {
            let sheet = |name: &str, rest: &str| read(format!("/0 ({name}) {rest}").as_bytes()).unwrap();
            let mut char_sheets = vec![sheet("Normal, localized", &format!("/6 << {normal} >>"))];
            char_sheets.extend(sheets.iter().map(|(name, rest)| sheet(name, rest)));
            let texts = Texts {
                stories: vec![],
                fonts: vec![],
                defaults: Val::Dict(BTreeMap::new()),
                para_defaults: Val::Dict(BTreeMap::new()),
                char_style_names: style_names(&char_sheets, NORMAL_CHAR_STYLE),
                char_sheets,
                para_sheets: vec![],
                para_style_names: vec![],
                frames: vec![],
                paints: HashMap::new(),
                default_black: Color::BLACK,
                kinsoku_sets: vec![],
                mojikumi_sets: vec![],
                scripts: Scripts::default(),
            };
            texts.character_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, own_data, &mut vec![])
        };
        let defs = |normal: &str, sheets: &[(&str, String)]| defs_in(false, normal, sheets);
        let d = DocSetup::default();
        // Each sheet over a Normal that is stroked, turned and optically kerned, and what it gives.
        let cases = [
            ("/4 false /5 15", json!({"leading": 30.0})),
            ("/4 true /5 15", json!({"leading": null})),
            ("/5 15", json!({})),
            ("/10 -725", json!({"rotation": -5.0})),
            ("/10 (up)", json!({"rotation": 0.0})),
            ("/11 0", json!({"kerning": 0.0, "opticalKerning": false})),
            ("/11 1", json!({"kerning": null, "opticalKerning": false})),
            ("/11 2", json!({"kerning": null, "opticalKerning": true})),
            ("/12 0", json!({"all_caps": false, "small_caps": null})),
            ("/12 1", json!({"all_caps": false, "small_caps": d.small_caps_size})),
            ("/12 2", json!({"all_caps": true, "small_caps": null})),
            ("/13 0", json!({"position": CharPosition::Normal})),
            ("/13 1", json!({"position": CharPosition::Superscript(d.superscript)})),
            ("/13 2", json!({"position": CharPosition::Subscript(d.subscript)})),
            ("/15 1", json!({"strikethrough": true})),
            ("/15 0", json!({"strikethrough": false})),
            ("/16 2", json!({"underline": true})),
            ("/16 true", json!({"underline": false})),
            ("/18 false /19 true /30 2", json!({"features": ["-liga", "dlig", "onum", "pnum"]})),
            ("/20 true", json!({"features": []})),
            ("/35 1", json!({"tateChuYoko": false, "standardVerticalRoman": true})),
            ("/35 2", json!({"tateChuYoko": false, "standardVerticalRoman": false})),
            ("/35 3", json!({"tateChuYoko": true, "standardVerticalRoman": false})),
            ("/38 3", json!({"language": "fr-CA"})),
            // The default language is set like another; a number that gives none isn't.
            ("/38 0", json!({"language": "en-US"})),
            ("/38 999", json!({})),
            ("/38 (3)", json!({})),
            ("/49 250", json!({"akiLeft": 250.0})),
            ("/50 1e9", json!({"akiRight": MAX_AKI})),
            ("/59 false", json!({"overprint_fill": false})),
            ("/59 true", json!({"overprint_fill": true})),
            ("/60 false", json!({"overprint_stroke": false})),
            // An overprint that isn't a Boolean isn't set.
            ("/59 (off)", json!({})),
            ("/60 0", json!({})),
            ("/61 1", json!({"stroke_cap": LineCap::Round})),
            ("/62 2", json!({"stroke_join": LineJoin::Bevel})),
            ("/63 3", json!({"stroke_width": 6.0})),
            ("/64 4", json!({"stroke_miter_limit": 4.0})),
            ("/64 1e9", json!({"stroke_miter_limit": 500.0})),
            ("/57 false /61 1 /63 3", json!({"stroke": Paint::None, "stroke_width": 0.0, "stroke_cap": LineCap::Round})),
            ("", json!({})),
        ];
        let names: Vec<_> = (0..cases.len()).map(|i| format!("Case {i}")).collect();
        let sheets: Vec<_> = names.iter().zip(&cases).map(|(name, (keys, _))| (name.as_str(), format!("/5 0 /6 << {keys} >>"))).collect();
        let normal = format!("/4 true /5 11 /10 30 /11 2 /35 1 /38 4 /49 5 /59 true /60 true {stroke}");
        let read_defs = defs(&normal, &sheets);
        assert_eq!(read_defs.len(), cases.len() + 1);
        for (def, (keys, attrs)) in read_defs[1..].iter().zip(&cases) {
            assert_eq!(json!(def.attrs), *attrs, "{keys}");
        }
        let normal = json!({
            "leading": null, "rotation": 30.0, "kerning": null, "opticalKerning": true, "language": "de", "akiLeft": 5.0,
            "stroke": red, "stroke_width": 2.0, "overprint_fill": true, "overprint_stroke": true,
        });
        assert_eq!(read_defs[0].name, NORMAL_CHAR_STYLE);
        assert_eq!(json!(read_defs[0].attrs), normal);

        // Over a style that turns both overprints on, such values leave them on.
        let sheets = [("On", "/5 0 /6 << /59 true /60 true >>".to_string()), ("Over", "/5 1 /6 << /59 (off) /60 0 >>".to_string())];
        let on = json!({"overprint_fill": true, "overprint_stroke": true});
        let read_defs = defs("", &sheets);
        let given: Vec<_> = read_defs.iter().map(|def| (def.name.as_str(), json!(def.attrs))).collect();
        assert_eq!(given, [("On", on.clone()), ("Over", on)]);

        // Normal has the Overprint Fill that the document's defaults give type, or the one that its sheet
        // sets. Without either it has no attributes, and isn't listed.
        for (defaults, normal, attrs) in [
            ("/59 true", "", Some(json!({"overprint_fill": true}))),
            ("/59 true", "/59 false", Some(json!({"overprint_fill": false}))),
            ("/59 false", "", None),
        ] {
            let mut texts = with_para_sheets(normal, &[("Normal", "")], "");
            texts.defaults = read(format!("/1 12 {defaults}").as_bytes()).unwrap();
            let read_defs = texts.character_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(read_defs.first().map(|def| json!(def.attrs)), attrs, "{defaults}, {normal}");
        }

        // Without Normal's stroke, a style has the stroke's attributes it sets, with a stroke or
        // without one.
        let bare = "/60 true /61 1 /62 1 /63 3 /64 4";
        let sheets = [
            ("Bare", format!("/5 0 /6 << {bare} >>")),
            ("Stroked", format!("/5 1 /6 << {stroke} >>")),
            ("Turned", "/5 2 /6 << /10 45 >>".to_string()),
            // The cap and join are Normal's.
            ("Own", format!("/5 0 /6 << {stroke} >>")),
        ];
        let read_defs = defs("/57 false /61 1 /62 2", &sheets);
        let all = |rest: serde_json::Value| {
            let mut all = json!({
                "stroke": red, "stroke_width": 6.0, "overprint_stroke": true, "stroke_cap": LineCap::Round, "stroke_join": LineJoin::Round,
                "stroke_miter_limit": 4.0,
            });
            all.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            all
        };
        let given: Vec<_> = read_defs.iter().map(|def| (def.name.as_str(), json!(def.attrs))).collect();
        let normal = json!({"stroke": Paint::None, "stroke_width": 0.0, "stroke_cap": LineCap::Round, "stroke_join": LineJoin::Bevel});
        let mut bare = all(json!({}));
        bare.as_object_mut().unwrap().remove("stroke");
        let own = json!({"stroke": red, "stroke_width": 2.0});
        assert_eq!(
            given,
            [(NORMAL_CHAR_STYLE, normal), ("Bare", bare), ("Stroked", all(json!({}))), ("Turned", all(json!({"rotation": 45.0}))), ("Own", own)]
        );

        // The style leaves the weight to Normal where Normal has it, and in VectorCraft's own data. One that
        // turns the stroke off has no weight.
        let (bare, weighed) = ("/57 false /63 1", format!("{stroke} /63 3"));
        let weighed = weighed.as_str();
        for (own_data, normal, keys, attrs) in [
            (false, weighed, stroke, json!({"stroke": red})),
            (true, weighed, stroke, json!({"stroke": red})),
            (true, bare, stroke, json!({"stroke": red})),
            (false, bare, stroke, json!({"stroke": red, "stroke_width": 2.0})),
            (true, bare, weighed, json!({"stroke": red, "stroke_width": 6.0})),
            (true, bare, "/57 false", json!({"stroke": Paint::None, "stroke_width": 0.0})),
        ] {
            let read_defs = defs_in(own_data, normal, &[("Own", format!("/5 0 /6 << {keys} >>"))]);
            assert_eq!(read_defs.last().map(|def| json!(def.attrs)), Some(attrs), "{own_data}, {normal}, {keys}");
        }
        // It sets Normal's weight where a paragraph style turns the stroke off and gives no weight 0.
        for (off, attrs) in [
            ("/57 false", json!({"stroke": red, "stroke_width": 6.0})),
            ("/57 false /63 1", json!({"stroke": red, "stroke_width": 6.0})),
            ("/57 false /63 0", json!({"stroke": red})),
            ("/63 1", json!({"stroke": red})),
        ] {
            let plain = format!("/5 << /32 << {off} >> >> /6 0");
            let mut texts = with_para_sheets(weighed, &[("Normal", ""), ("Plain", plain.as_str())], "/32 << /38 0 >>");
            texts.char_sheets.push(read(format!("/0 (Own) /5 0 /6 << {stroke} >>").as_bytes()).unwrap());
            texts.char_style_names.push(Some("Own".to_string()));
            let read_defs = texts.character_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(read_defs.last().map(|def| json!(def.attrs)), Some(attrs), "{off}");
        }
        // So does a paragraph style over a Normal paragraph style that does that. Both set the weight where only the
        // document's defaults give Normal's stroke and weight, which the Normal style then lacks.
        let (set, left) = (json!({"stroke": red, "stroke_width": 6.0}), json!({"stroke": red}));
        for (defaults, normal, normal_paragraph, attrs) in [
            ("", weighed, "/57 false", &set),
            ("", weighed, "/57 false /63 0", &left),
            ("", weighed, "/8 20", &left),
            (weighed, "", "/8 20", &set),
            (weighed, "/63 3", "/8 20", &left),
            (weighed, "/57 true", "/8 20", &left),
        ] {
            let under = format!("/5 << /32 << {normal_paragraph} >> >>");
            let own = format!("/5 << /32 << {stroke} >> >> /6 0");
            let mut texts = with_para_sheets(normal, &[("Normal", under.as_str()), ("Own", own.as_str())], "/32 << /38 0 >>");
            texts.defaults = read(format!("/1 12 {defaults}").as_bytes()).unwrap();
            texts.char_sheets.push(read(format!("/0 (Own) /5 0 /6 << {stroke} >>").as_bytes()).unwrap());
            texts.char_style_names.push(Some("Own".to_string()));
            let characters = texts.character_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            let paragraphs = texts.paragraph_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            let what = format!("{defaults}, {normal}, {normal_paragraph}");
            assert_eq!(characters.last().map(|def| json!(def.attrs)).as_ref(), Some(attrs), "{what}");
            assert_eq!(paragraphs.last().map(|def| json!(def.char_attrs)).as_ref(), Some(attrs), "{what}");
        }
        // Beside a paragraph style that gives a weight, only type in the style over a stroke turned off makes it set the
        // weight. The first paragraph is Heavy and the second Off. The last run takes the rest of the text.
        for (text, runs, attrs) in [
            ("ab", "<< /0 << /0 1 >> /1 1 >>", &set),
            ("ab", "<< /0 << /0 1 >> /1 1 >> << /0 << /0 0 >> /1 1 >>", &left),
            ("ab", "<< /0 << /0 0 >> /1 1 >> << /0 << /0 1 >> /1 1 >>", &set),
            ("a", "<< /0 << /0 1 >> /1 2 >>", &left),
        ] {
            let sheets = [("Normal", ""), ("Heavy", "/5 << /32 << /63 5 >> >> /6 0"), ("Off", "/5 << /32 << /57 false >> >> /6 0")];
            let mut texts = with_para_sheets(weighed, &sheets, "/32 << /38 0 >>");
            let paras = "<< /0 << /0 1 >> /1 1 >> << /0 << /0 2 >> /1 1 >>";
            texts.stories = vec![read(format!("/0 << /0 ({text}) /5 << /0 [ {paras} ] >> /6 << /0 [ {runs} ] >> >>").as_bytes()).unwrap()];
            texts.char_sheets.push(read(format!("/0 (Own) /5 0 /6 << {stroke} >>").as_bytes()).unwrap());
            texts.char_style_names.push(Some("Own".to_string()));
            let characters = texts.character_style_defs(2.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(characters.last().map(|def| json!(def.attrs)).as_ref(), Some(attrs), "{text}, {runs}");
        }

        // Normal's own Tate-chu-yoko and rotated baseline direction are the document's.
        for (keys, attrs) in [
            ("/35 1", None),
            ("/35 2", Some(json!({"tateChuYoko": false, "standardVerticalRoman": false}))),
            ("/35 3", Some(json!({"tateChuYoko": true, "standardVerticalRoman": false}))),
        ] {
            assert_eq!(defs(keys, &[]).first().map(|def| json!(def.attrs)), attrs, "{keys}");
        }
    }

    /// In data that VectorCraft didn't write, a style with a stroke sets the weight at its own scale where the definitions
    /// under it give another one, also one that the Normal paragraph style has only in its definition. It leaves the weight
    /// to them where they give that one, a character style also to the paragraph style that gives its type a weight, and in
    /// VectorCraft's own data each style does. Type in the styles then has the weight of the file at their scale.
    #[test]
    fn a_style_sets_a_weight_that_comes_from_a_style_of_another_scale() {
        let stroke = "/57 true /54 << /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >>";
        let weighed = format!("{stroke} /63 3");
        let texts_of = |sheets: &[(&str, &str)]| {
            let mut texts = with_para_sheets(&weighed, sheets, "/32 << /38 0 >>");
            texts.char_sheets.push(read(format!("/0 (Own) /5 0 /6 << {stroke} >>").as_bytes()).unwrap());
            texts.char_style_names.push(Some("Own".to_string()));
            texts
        };
        let scales = |normal: &str, under: f64, own: f64| HashMap::from([(normal.to_string(), under), ("Own".to_string(), own)]);
        let weight = |attrs: &serde_json::Map<String, serde_json::Value>| attrs.get("stroke_width").and_then(serde_json::Value::as_f64);
        let own = format!("/5 << /32 << {stroke} >> >> /6 0");
        // The scales of the Normal character and paragraph styles, and those of the own ones. The Normal character style gives
        // the weight 3, and the Normal paragraph style none, 5, or a stroke alone, all drawn twice as large.
        for (own_data, normal_paragraph, normal_scales, own_scales, weights) in [
            (false, "/8 20", [1.0, 1.0], [1.0, 1.0], [None, None]),
            (false, "/8 20", [1.0, 1.0], [2.0, 2.0], [Some(12.0), Some(12.0)]),
            (false, "/8 20", [2.0, 1.0], [2.0, 2.0], [None, None]),
            (true, "/8 20", [1.0, 1.0], [2.0, 2.0], [None, None]),
            (false, "/63 5", [1.0, 2.0], [2.0, 2.0], [None, None]),
            (false, "/63 5", [2.0, 1.0], [2.0, 2.0], [Some(20.0), Some(20.0)]),
            (false, stroke, [2.0, 1.0], [2.0, 2.0], [Some(12.0), Some(12.0)]),
            (false, stroke, [2.0, 1.0], [1.0, 1.0], [None, None]),
            // The own paragraph style, which can be under the character style, has another weight than the Normal styles.
            (false, "/8 20", [1.0, 1.0], [1.0, 2.0], [Some(6.0), Some(12.0)]),
            (false, "/8 20", [1.0, 1.0], [2.0, 1.0], [Some(12.0), None]),
        ] {
            let under = format!("/5 << /32 << {normal_paragraph} >> >>");
            let texts = texts_of(&[("Normal", under.as_str()), ("Own", own.as_str())]);
            let characters = scales(NORMAL_CHAR_STYLE, normal_scales[0], own_scales[0]);
            let paragraphs = scales(NORMAL_PARA_STYLE, normal_scales[1], own_scales[1]);
            let character_defs = texts.character_style_defs(2.0, &characters, &paragraphs, 1.0, own_data, &mut vec![]);
            let paragraph_defs = texts.paragraph_style_defs(2.0, &paragraphs, &characters, 1.0, own_data, &mut vec![]);
            let given = [character_defs.last().map(|def| weight(&def.attrs)), paragraph_defs.last().map(|def| weight(&def.char_attrs))];
            let what = format!("{own_data}, {normal_paragraph}, {own_scales:?} over {normal_scales:?}");
            assert_eq!(given, weights.map(Some), "{what}");
            if own_data {
                continue;
            }
            let normal = character_defs.first().and_then(|def| weight(&def.attrs));
            let styles = vectorcraft_doc::text::TypeStyles::new(&character_defs, &paragraph_defs, CharStyle::default());
            let in_file = if normal_paragraph == "/63 5" { 5.0 } else { 3.0 };
            for (paragraph, character, scale) in
                [(None, Some("Own"), own_scales[0]), (Some("Own"), None, own_scales[1]), (Some("Own"), Some("Own"), own_scales[0])]
            {
                let drawn = weight(&styles.attrs_over_normal(paragraph, character)).or(normal);
                assert_eq!(drawn, Some(in_file * scale * 2.0), "{what}: type in {character:?} and {paragraph:?}");
            }
        }
        // Over a paragraph style that turns the stroke off beside a weight of its own, the character style sets that weight,
        // and over the Normal paragraph style alone the one of that style. So does one that has the color of a stroke alone,
        // whose type has no stroke in the paragraph that turns it off.
        let color_alone = stroke.trim_start_matches("/57 true ");
        for (paragraph, keys, given) in [("1", stroke, 28.0), ("0", stroke, 20.0), ("1", color_alone, 20.0)] {
            let sheets = [("Normal", "/5 << /32 << /63 5 >> >>"), ("Off", "/5 << /32 << /57 false /63 7 >> >> /6 0")];
            let mut texts = texts_of(&sheets);
            texts.char_sheets[1] = read(format!("/0 (Own) /5 0 /6 << {keys} >>").as_bytes()).unwrap();
            let runs = format!("/5 << /0 [ << /0 << /0 {paragraph} >> /1 1 >> ] >> /6 << /0 [ << /0 << /0 1 >> /1 1 >> ] >>");
            texts.stories = vec![read(format!("/0 << /0 (a) {runs} >>").as_bytes()).unwrap()];
            let defs = texts.character_style_defs(2.0, &scales(NORMAL_CHAR_STYLE, 1.0, 2.0), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(defs.last().and_then(|def| weight(&def.attrs)), Some(given), "{keys} over paragraph style {paragraph}");
        }
        // Type in the character style is in a paragraph that gives no weight, in one whose style does, and in one that gives a
        // weight itself where no paragraph style does. An empty story has the style of its first run, and
        // the return that ends a story is no type.
        let heavy = "/5 << /32 << /63 5 >> >> /6 0";
        let (sheets, itself) = ([("Normal", ""), ("Heavy", heavy)], format!("<< {heavy} >>"));
        let (in_own, after_normal) = ("<< /0 << /0 1 >> /1 1 >>", "<< /0 << /0 0 >> /1 0 >> << /0 << /0 1 >> /1 1 >>");
        for (sheets, text, paragraph, runs, given) in [
            (&sheets[..], "a", "0", in_own, Some(12.0)),
            (&sheets[..], "a", "1", in_own, None),
            (&sheets[..1], "a", itself.as_str(), in_own, None),
            (&sheets[..], "", "0", in_own, Some(12.0)),
            (&sheets[..], "", "1", in_own, None),
            (&sheets[..], "", "1", after_normal, Some(12.0)),
            (&sheets[..], "\\r", "1", in_own, None),
            (&sheets[..], "a\\r", "1", "<< /0 << /0 0 >> /1 1 >> << /0 << /0 1 >> /1 1 >>", Some(12.0)),
        ] {
            let mut texts = texts_of(sheets);
            let runs = format!("/5 << /0 [ << /0 << /0 {paragraph} >> /1 2 >> ] >> /6 << /0 [ {runs} ] >>");
            texts.stories = vec![read(format!("/0 << /0 ({text}) {runs} >>").as_bytes()).unwrap()];
            let defs = texts.character_style_defs(2.0, &scales(NORMAL_CHAR_STYLE, 1.0, 2.0), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(defs.last().map(|def| weight(&def.attrs)), Some(given), "{text:?} in {runs} over {} sheets", sheets.len());
        }
    }

    #[test]
    fn duplicate_paragraph_style_names_are_not_bound() {
        let sheets = vec![
            read(b"/0 (Normal)").unwrap(),
            read(b"/0 (Shared) /5 << /2 4 >>").unwrap(),
            read(b"/0 (Shared) /5 << /2 9 >>").unwrap(),
            read(b"/0 ([Normal Paragraph Style])").unwrap(),
            read(format!("/0 ({})", "x".repeat(MAX_STYLE_NAME_BYTES + 1)).as_bytes()).unwrap(),
        ];
        let names = style_names(&sheets, NORMAL_PARA_STYLE);
        assert_eq!(names[0].as_deref(), Some(NORMAL_PARA_STYLE));
        assert!(names[1..].iter().all(Option::is_none));
    }

    /// A story's paragraphs take at most [`MAX_STORY_TABS`] tab stops in all (a paragraph style's
    /// are copied into each paragraph): those past it take the default stops, and the story says so.
    #[test]
    fn a_story_s_tab_stops_are_bounded() {
        let mut budget = 3;
        let mut tabs = vec![TabStop { position: 1.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }; 2];
        assert!(!spend_tabs(&mut tabs, &mut budget) && tabs.len() == 2 && budget == 1);
        assert!(spend_tabs(&mut tabs, &mut budget) && tabs.is_empty() && budget == 1);
        // Paragraphs of a style with MAX_TABS stops each, more than the story takes.
        let stop = TabStop { position: 1.0, align: TabAlign::Left, leader: String::new(), align_on: '.' };
        let para = Para { tabs: vec![stop; MAX_TABS], ..Para::default() };
        let count = MAX_STORY_TABS / MAX_TABS + 2;
        let s = story(&"a\r".repeat(count), &[0.0], &para);
        assert!(!s.tabs_left_out());
        let styles = s.paragraph_styles(&format!("{}a", "a\n".repeat(count - 1)), 1.0);
        assert_eq!(styles.len(), count);
        assert!(s.tabs_left_out());
        assert_eq!(styles.iter().map(|p| p.tabs.len()).sum::<usize>(), MAX_STORY_TABS);
        assert!(styles.last().is_some_and(|p| p.tabs.is_empty()));
    }

    /// A story read from a text document whose paragraphs take a style's stops holds at most
    /// [`MAX_STORY_TABS`] of them: the paragraphs past those hold no memory for stops.
    #[test]
    fn a_story_holds_no_memory_for_the_tab_stops_past_its_limit() {
        let stops: String = (0..MAX_TABS).map(|i| format!("<< /0 {i} >> ")).collect();
        let (full, count) = (MAX_STORY_TABS / MAX_TABS, MAX_STORY_TABS / MAX_TABS + 8);
        let paras = "<< /0 << /0 1 >> /1 2 >> ".repeat(count);
        let story = format!("/0 << /0 ({}) /5 << /0 [ {paras}] >> >> /1 << /0 [ << /0 0 >> ] >>", "a\r".repeat(count));
        let texts = Texts {
            stories: vec![read(story.as_bytes()).unwrap()],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![read(b"/5 << >>").unwrap(), read(format!("/5 << /30 << /0 [ {stops}] >> >>").as_bytes()).unwrap()],
            para_style_names: vec![],
            frames: vec![read(b"/0 << /0 [ 10 20 ] /2 << /0 0 >> >>").unwrap()],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let s = texts.story(0).unwrap();
        assert_eq!(s.paras.len(), count);
        assert!(s.tabs_left_out());
        assert!(s.paras[..full].iter().all(|(_, p)| p.tabs.len() == MAX_TABS));
        assert!(s.paras[full..].iter().all(|(_, p)| p.tabs.capacity() == 0));
    }

    /// Where point type lies runs along its baseline: a label turned a quarter (as a vertical
    /// dimension's is) lies in a tall box, not a wide one.
    #[test]
    fn point_type_lies_along_its_baseline() {
        let para = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        }
        .para(None);
        let mut s = story(" 80 mm ", &[0.0], &para);
        let size = |s: &Story| s.region((0.0, 0.0), Affine::IDENTITY).map(|r| (r.width(), r.height())).unwrap();
        let (w, h) = size(&s);
        assert!(w > 3.0 * h, "level: {w} × {h}");
        // Turned −90° on the canvas (y down): the baseline runs down the page.
        s.frames = vec![FrameKind::Point([0.0, 1.0, -1.0, 0.0, 0.0, 0.0])];
        let (w, h) = size(&s);
        assert!(h > 3.0 * w, "turned: {w} × {h}");
        // Vertical type lies down the page without a turn.
        s.frames = vec![FrameKind::Point([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])];
        s.vertical = true;
        let (w, h) = size(&s);
        assert!(h > 3.0 * w, "vertical: {w} × {h}");
        // The frame's matrix scales it along its lines and across them, down the page here.
        let sized = |s: &Story, (w, h): (f64, f64), what: &str| {
            let got = size(s);
            assert!((got.0 - w).abs() < 1e-6 && (got.1 - h).abs() < 1e-6, "{what}: {got:?}, not {w} × {h}");
        };
        s.frames = vec![FrameKind::Point([2.0, 0.0, 0.0, 10.0, 0.0, 0.0])];
        sized(&s, (2.0 * w, 10.0 * h), "vertical, scaled");
        s.vertical = false;
        sized(&s, (2.0 * h, 10.0 * w), "level, scaled");
        // Type on a path reaches as far from it as its size at the frame's scale.
        let on_path = |across: f64, down: f64| FrameKind::OnPath {
            segments: vec![[0.0, 0.0, 0.0, 0.0, 30.0, 0.0, 30.0, 0.0]],
            start: 0.0,
            end: 1.0,
            options: PathFrame::default(),
            matrix: [across, 0.0, 0.0, down, 0.0, 0.0],
        };
        s.frames = vec![on_path(1.0, 1.0)];
        let (w, h) = size(&s);
        s.frames = vec![on_path(10.0, 10.0)];
        sized(&s, (w + 9.0 * h, 10.0 * h), "on a path, scaled");
        // Stretched, it reaches as far as the longer way takes it.
        s.frames = vec![on_path(1.0, 10.0)];
        sized(&s, (w + 9.0 * h, 10.0 * h), "on a path, stretched");
    }

    /// A vertical layout's lines run down the canvas from the anchor, each next one further left:
    /// the second column starts one line pitch left of the first, and a centred column (its start
    /// before the anchor) starts higher up.
    #[test]
    fn vertical_lines_start_down_the_canvas_each_further_left() {
        let mut s = story("ab\rc\rde\r", &[0.0, 14.4, 28.8], &Para::default());
        s.vertical = true;
        s.lines[2].0 = -12.0;
        s.anchor = (CANVAS_CENTRE + 100.0, CANVAS_CENTRE - 50.0);
        let starts: Vec<(f64, f64)> = s.line_starts((0.0, 0.0)).into_iter().map(|(_, p)| p).collect();
        let [a, b, c] = starts.as_slice() else { panic!("{starts:?}") };
        assert!((a.0 - 100.0).abs() < 1e-9 && (a.1 - 50.0).abs() < 1e-9, "the first column at the anchor: {a:?}");
        assert!((b.0 - 85.6).abs() < 1e-9 && (b.1 - 50.0).abs() < 1e-9, "the next one to the left: {b:?}");
        assert!((c.0 - 71.2).abs() < 1e-9 && (c.1 - 62.0).abs() < 1e-9, "a centred one higher (the art is y up): {c:?}");
    }

    /// Key 1 of what a frame carries is its orientation: 2 vertical; 0, none or any other value
    /// horizontal.
    #[test]
    fn a_frame_is_vertical_only_at_orientation_two() {
        let frame = |carries: &str| read(format!("/0 << /2 << /0 0 {carries} >> >>").as_bytes()).unwrap();
        let cases = ["/1 2", "/1 0", "", "/1 1", "/1 2.5", "/1 -2", "/1 (2)", "/1 1e300", "/1 true", "/1 [ 2 ]"];
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: cases.iter().map(|c| frame(c)).collect(),
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let vertical: Vec<bool> = (0..cases.len() + 1).map(|i| texts.frame_vertical(i)).collect();
        assert_eq!(vertical, [true, false, false, false, false, false, false, false, false, false, false]);
    }

    /// Key 35 of a character style at 3 is Tate-chu-yoko; its other values (1 and 2, how half-width
    /// characters stand in a column) and values that aren't that number aren't.
    #[test]
    fn baseline_direction_three_is_tate_chu_yoko() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: read(b"/35 1").unwrap(),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![read(b"/0 ([Normal Character Style]) /6 << >>").unwrap(), read(b"/0 (Block) /6 << /35 3 >>").unwrap()],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let tcy = |run: &[u8]| texts.style(Some(&read(run).unwrap())).tate_chu_yoko;
        assert!(tcy(b"/6 << /35 3 >>"), "the run's own");
        assert!(tcy(b"/5 1 /6 << >>"), "its character style's");
        assert!(!tcy(b"/5 1 /6 << /35 1 >>"), "the run's own wins");
        for other in [&b"/6 << >>"[..], b"/6 << /35 2 >>", b"/6 << /35 3.5 >>", b"/6 << /35 (3) >>", b"/6 << /35 -3 >>", b"/6 << /35 1e308 >>"] {
            assert!(!tcy(other), "{}", String::from_utf8_lossy(other));
        }
    }

    /// Key 35 of a character style at 1 (Standard) is Standard Vertical Roman Alignment, from the
    /// run, its character style or the document's defaults; at 2 (rotated), 3 (Tate-chu-yoko), a
    /// value that isn't one of those numbers, or with no key anywhere it is off.
    #[test]
    fn baseline_direction_one_is_standard_vertical_roman_alignment() {
        let texts = |defaults: &[u8]| Texts {
            stories: vec![],
            fonts: vec![],
            defaults: read(defaults).unwrap(),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![read(b"/0 ([Normal Character Style]) /6 << >>").unwrap(), read(b"/0 (Rotated) /6 << /35 2 >>").unwrap()],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let roman = |defaults: &[u8], run: &[u8]| texts(defaults).style(Some(&read(run).unwrap())).standard_vertical_roman;
        assert!(roman(b"/35 1", b"/6 << >>"), "the document's defaults");
        assert!(roman(b"/35 2", b"/6 << /35 1 >>"), "the run's own");
        assert!(!roman(b"/35 1", b"/6 << /35 2 >>"), "the run's own rotated");
        assert!(!roman(b"/35 1", b"/5 1 /6 << >>"), "its character style's");
        assert!(roman(b"/35 2", b"/5 1 /6 << /35 1 >>"), "the run's own wins over its style");
        assert!(!roman(b"/0 0", b"/6 << >>"), "no key: off");
        for other in
            [&b"/6 << /35 3 >>"[..], b"/6 << /35 1.5 >>", b"/6 << /35 (1) >>", b"/6 << /35 -1 >>", b"/6 << /35 true >>", b"/6 << /35 [ 1 ] >>"]
        {
            assert!(!roman(b"/0 0", other), "{}", String::from_utf8_lossy(other));
        }
        assert!(texts(b"/35 3").style(None).tate_chu_yoko && !texts(b"/35 3").style(None).standard_vertical_roman);
    }

    #[test]
    fn a_run_keeps_its_dictionary_language_and_named_style_default() {
        let doc = b"/DocumentResources << /FontSet << /Resources [ ] >> /TextFrameSet << /Resources [ ] >> \
            /StyleSheetSet << /Resources [ << /Resource << /Features << >> >> >> \
            << /Resource << /Features << /Language 14 >> >> >> \
            << /Resource << /Features << /Language 999 >> >> >> ] >> >> \
            /DocumentObjects << /TextObjects [ ] /OriginalNormalStyleFeatures << /Language 2 >> >>";
        let data = format!("%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n", crate::ps::ascii85(doc));
        let texts = Texts::read(data.as_bytes()).unwrap();
        let language = |run: &[u8]| {
            let style = texts.style(Some(&read(run).unwrap()));
            char_style(&style, 1.0, Affine::IDENTITY).language
        };
        assert_eq!(language(b"/6 << >>").as_deref(), Some("fr"), "the document default");
        assert_eq!(language(b"/5 1 /6 << >>").as_deref(), Some("en-GB"), "the named style");
        assert_eq!(language(b"/5 2 /6 << >>").as_deref(), Some("fr"), "an invalid named style leaves the document default");
        assert_eq!(language(b"/5 1 /6 << /38 3 >>").as_deref(), Some("fr-CA"), "the run's own language");
        assert_eq!(language(b"/5 1 /6 << /38 0 >>").as_deref(), Some("en-US"), "an explicit English override");
        for bad in [&b"-1"[..], b"3.5", b"(3)", b"999", b"true"] {
            let run = [&b"/5 1 /6 << /38 "[..], bad, b" >>"].concat();
            assert_eq!(language(&run).as_deref(), Some("en-GB"), "{}", String::from_utf8_lossy(bad));
        }
    }

    /// Keys 49 and 50 of a character style are Insert Aki Left and Right in 1/1000 em, each from the
    /// run, its character style and the styles that is based on, `[Normal Character Style]`, then the
    /// document's defaults. A run's own 0 wins over a style's value, a value past 1000 is 1000, and a
    /// negative value, one that is not a number or no key at all is 0.
    #[test]
    fn a_run_keeps_its_insert_aki() {
        let texts = |defaults: &[u8], normal: &[u8]| Texts {
            stories: vec![],
            fonts: vec![],
            defaults: read(defaults).unwrap(),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![
                read(&[&b"/0 ([Normal Character Style]) /6 << "[..], normal, b" >>"].concat()).unwrap(),
                read(b"/0 (Base) /6 << /49 125.0 >>").unwrap(),
                read(b"/0 (Spaced) /5 1 /6 << /50 500.0 >>").unwrap(),
            ],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let aki = |defaults: &[u8], normal: &[u8], run: &[u8]| {
            let s = texts(defaults, normal).style(Some(&read(run).unwrap()));
            (s.aki_left, s.aki_right)
        };
        assert_eq!(aki(b"/0 0", b"", b"/6 << /49 250.0 /50 750.0 >>"), (250.0, 750.0), "the run's own");
        assert_eq!(aki(b"/0 0", b"", b"/5 2 /6 << >>"), (125.0, 500.0), "its style's, and the style that is based on");
        assert_eq!(aki(b"/0 0", b"", b"/5 2 /6 << /49 0.0 /50 0 >>"), (0.0, 0.0), "the run's own zero wins");
        assert_eq!(aki(b"/49 10.0 /50 20.0", b"/49 30.0", b"/6 << >>"), (30.0, 20.0), "Normal, then the document's");
        assert_eq!(aki(b"/49 10.0 /50 20.0", b"", b"/6 << >>"), (10.0, 20.0), "the document's");
        assert_eq!(aki(b"/0 0", b"", b"/6 << >>"), (0.0, 0.0), "no key");
        assert_eq!(aki(b"/0 0", b"", b"/6 << /49 1000.5 /50 1e300 >>"), (MAX_AKI, MAX_AKI), "clamped");
        for bad in [&b"-1.0"[..], b"-250", b"(125)", b"true", b"[ 125 ]", b"1e400", b"-1e400"] {
            let run = [&b"/5 2 /6 << /49 "[..], bad, b" /50 ", bad, b" >>"].concat();
            assert_eq!(aki(b"/0 0", b"", &run), (0.0, 0.0), "{}", String::from_utf8_lossy(bad));
        }
        // In ems of the type's size: the art's scale leaves it as it is.
        let s = texts(b"/0 0", b"").style(Some(&read(b"/6 << /49 250.0 /50 125.0 >>").unwrap()));
        let c = char_style(&s, 10.0, Affine::IDENTITY);
        assert_eq!((c.aki_left, c.aki_right), (250.0, 125.0));
    }

    /// Keys 61, 62 and 64 of a character style are its stroke's cap (0 butt, 1 round, 2
    /// projecting), join (0 miter, 1 round, 2 bevel) and miter limit, from the run, its character
    /// style or the document's defaults. A value that isn't one of theirs keeps the default, a miter
    /// limit past 500 is 500, and type without a stroke has them too.
    #[test]
    fn a_run_keeps_its_stroke_cap_join_and_miter_limit() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: read(b"/57 true /54 << /0 << /0 0 /1 [ 1.0 1.0 ] >> >> /64 4.0").unwrap(),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![read(b"/0 ([Normal Character Style]) /6 << >>").unwrap(), read(b"/0 (Rounded) /6 << /61 1 /62 1 >>").unwrap()],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let stroke = |run: &[u8]| {
            let s = char_style(&texts.style(Some(&read(run).unwrap())), 1.0, Affine::IDENTITY);
            (s.stroke_cap, s.stroke_join, s.stroke_miter_limit)
        };
        assert_eq!(stroke(b"/6 << /61 2 /62 2 /64 2.5 >>"), (LineCap::Square, LineJoin::Bevel, 2.5), "the run's own");
        assert_eq!(stroke(b"/5 1 /6 << >>"), (LineCap::Round, LineJoin::Round, 4.0), "its character style's and the defaults'");
        assert_eq!(stroke(b"/5 1 /6 << /62 0 >>"), (LineCap::Round, LineJoin::Miter, 4.0), "the run's own wins over its style");
        assert_eq!(stroke(b"/6 << >>"), (LineCap::Butt, LineJoin::Miter, 4.0), "the defaults'");
        assert_eq!(stroke(b"/6 << /64 1 >>").2, 1.0);
        assert_eq!(stroke(b"/6 << /64 1e9 >>").2, 500.0);
        for bad in [
            &b"/6 << /61 3 /62 3 /64 0.5 >>"[..],
            b"/6 << /61 -1 /62 -1 /64 -4 >>",
            b"/6 << /61 1.5 /62 0.5 /64 NaN >>",
            b"/6 << /61 (1) /62 (1) /64 inf >>",
            b"/6 << /61 true /62 [ 1 ] /64 (4) >>",
            b"/6 << /61 1e308 /62 /Round /64 -inf >>",
        ] {
            assert_eq!(stroke(bad), (LineCap::Butt, LineJoin::Miter, 10.0), "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(stroke(b"/5 1 /6 << /57 false >>"), (LineCap::Round, LineJoin::Round, 4.0), "no stroke");
    }

    /// Type without a stroke has the stroke weight that the nearest of its own attributes, its
    /// character style's and its paragraph style's give, and none where that one turns the stroke
    /// off or where only the Normal character style gives one. Stroked type has Normal's too.
    #[test]
    fn type_without_a_stroke_takes_the_weight_its_styles_give() {
        let sheets = [("Normal", "/5 << >>"), ("Heavy", "/5 << /32 << /63 5 >> >> /6 0"), ("Off", "/5 << /32 << /57 false /63 5 >> >> /6 0")];
        let mut texts = with_para_sheets("/57 false /63 2", &sheets, "");
        for sheet in ["/0 (Bold) /5 0 /6 << /63 3 >>", "/0 (Bare) /5 0 /6 << /57 false /63 3 >>", "/0 (Plain) /5 0 /6 << /61 1 >>"] {
            texts.char_sheets.push(read(sheet.as_bytes()).unwrap());
        }
        texts.char_style_names.extend(["Bold", "Bare", "Plain"].map(|name| Some(name.to_string())));
        let weight = |paragraph: usize, run: &str| {
            let given = texts.para_characters(texts.para_sheets.get(paragraph));
            let s = texts.character_style(Some(&read(run.as_bytes()).unwrap()), MAX_SHEETS_BASED_ON, &given);
            char_style(&s, 10.0, Affine::IDENTITY).stroke_width
        };
        let stroked = "/57 true /54 << /0 << /0 0 /1 [ 1.0 1.0 ] >> >>";
        for (paragraph, run, expected) in [
            (0, "/5 0 /6 << >>".to_string(), 0.0),
            (0, format!("/5 0 /6 << {stroked} >>"), 20.0),
            (0, "/5 0 /6 << /63 4 >>".to_string(), 40.0),
            (0, "/5 0 /6 << /57 false /63 4 >>".to_string(), 0.0),
            (0, "/5 1 /6 << >>".to_string(), 30.0),
            (0, "/5 1 /6 << /57 false >>".to_string(), 0.0),
            (0, format!("/5 1 /6 << {stroked} >>"), 30.0),
            (0, "/5 2 /6 << >>".to_string(), 0.0),
            (0, "/5 3 /6 << >>".to_string(), 0.0),
            (1, "/5 0 /6 << >>".to_string(), 50.0),
            (1, "/5 1 /6 << >>".to_string(), 30.0),
            (1, "/5 2 /6 << >>".to_string(), 0.0),
            (1, "/5 3 /6 << >>".to_string(), 50.0),
            (2, "/5 0 /6 << >>".to_string(), 0.0),
            (2, "/5 1 /6 << >>".to_string(), 30.0),
            (2, format!("/5 0 /6 << {stroked} >>"), 50.0),
            // A weight that isn't one is that of a stroke without the key.
            (0, "/5 0 /6 << /63 -1 >>".to_string(), 10.0),
            (0, "/5 0 /6 << /63 (4) >>".to_string(), 10.0),
        ] {
            assert_eq!(weight(paragraph, &run), expected, "paragraph sheet {paragraph}, {run}");
        }
    }

    /// What `f` gives, and how many times it calls [`Val::num`] ([`NUMBERS_READ`]).
    fn numbers_read<T>(f: impl FnOnce() -> T) -> (T, u64) {
        let before = NUMBERS_READ.get();
        let out = f();
        (out, NUMBERS_READ.get() - before)
    }

    /// A paint's color comes from the first values of its list, as many as its kind has. A list that
    /// goes on past them costs no more numbers read than one of the right length, and what follows
    /// needn't be numbers.
    #[test]
    fn a_paints_values_past_its_color_are_not_read() {
        let color = |kind: &str, values: &str| numbers_read(|| paint(&read(format!("/0 << /0 {kind} /1 [ {values} ] >>").as_bytes()).unwrap()));
        assert_eq!(color("0", "1 0.25").0, Some(Color::gray(0.75)));
        assert_eq!(color("1", "1 0.2 0.4 0.6").0, Some(Color::rgb(0.2, 0.4, 0.6)));
        for (kind, values) in [("0", "1"), ("1", "1 0.2 0.4"), ("2", "1 0 0.5 0.5")] {
            assert_eq!(color(kind, values).0, None, "a value short: kind {kind}");
        }
        assert_eq!(color("1", "1 0.2 /nil 0.6").0, None, "a value that isn't a number");
        let (other, read_none) = color("3", "");
        assert_eq!(other, None);
        assert_eq!(color("3", "1 0.2 0.4 0.6"), (None, read_none), "another kind's values aren't read");
        let (nil, read_none) = color("/nil", "");
        assert_eq!(nil, None);
        assert_eq!(color("/nil", "1 0.2 0.4 0.6"), (None, read_none), "a nil kind's values aren't read");
        assert_eq!(color("0", "1 0.25 /nil").0, Some(Color::gray(0.75)), "past a gray's values");
        assert_eq!(color("1", "1 0.2 0.4 0.6 /nil").0, Some(Color::rgb(0.2, 0.4, 0.6)), "past an RGB color's values");
        let (cmyk, read_right) = color("2", "1 0 0.5 0.5 0");
        assert_eq!(cmyk, Some(Color::cmyk(0.0, 0.5, 0.5, 0.0)));
        let (long, read_long) = color("2", &format!("1 0 0.5 0.5 0 {}", vec!["0.7"; 100_000].join(" ")));
        assert_eq!(long, cmyk);
        assert!(read_long <= read_right, "{read_long} numbers read of the long list, {read_right} of the right one");
    }

    /// The pattern "Dots", its tile's corner at `at`.
    fn dots_at(at: (f64, f64)) -> Paint {
        Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate(at) }
    }

    /// Texts whose characters may name the art style "Anon 1", which paints with "Dots" at (10, 20)
    /// in art space, and "Solid", which isn't a pattern.
    fn patterned_texts() -> Texts {
        let patterns = [("Anon 1", dots_at((10.0, 20.0))), ("Solid", Paint::solid(Color::WHITE))];
        Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        }
        .with_paints(patterns.map(|(name, p)| (name.to_string(), type_paint(p))).into())
    }

    /// `paint` as an art style gives it to type, with all of a file's room for copies.
    fn type_paint(paint: Paint) -> Arc<TypePaint> {
        TypePaint::of(paint, crate::import::ai::MAX_TYPE_PAINT)
    }

    /// The character style of `s` with its gradients.
    fn char_style(s: &Style, scale: f64, to_text: Affine) -> CharStyle {
        super::char_style(s, scale, to_text, |_| true)
    }

    /// Key 5 of a run's fill or stroke names the art style that paints it: one that paints with a
    /// pattern gives the run that pattern in place of the colour of key 0 (black), placed in the
    /// type's text space where art space has it. A fill or stroke that is off stays off, and a
    /// key 5 that isn't the name of such a style, or isn't a name at all, keeps the colour.
    #[test]
    fn a_run_painted_by_a_patterns_art_style_takes_the_pattern() {
        // GUARDS: type a pattern paints came in black, the colour key 0 keeps for it.
        let texts = patterned_texts();
        let black_paint = Paint::solid(Color::gray(1.0));
        let to_text = Affine::translate((-4.0, -5.0));
        let paints = |run: &str| {
            let s = char_style(&texts.style(Some(&read(run.as_bytes()).unwrap())), 1.0, to_text);
            (s.fill, s.stroke)
        };
        let black = |style: &str| format!("<< /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> {style} >>");
        let fill = |style: &str| paints(&format!("/6 << /53 {} >>", black(style)));
        assert_eq!(fill("/5 (Anon 1)"), (dots_at((6.0, 15.0)), Paint::None));
        let stroke = paints(&format!("/6 << /53 {} /57 true /54 {} >>", black(""), black("/5 (Anon 1)")));
        assert_eq!(stroke, (black_paint.clone(), dots_at((6.0, 15.0))));
        // Off.
        assert_eq!(paints(&format!("/6 << /56 false /53 {} >>", black("/5 (Anon 1)"))), (Paint::None, Paint::None));
        assert_eq!(paints(&format!("/6 << /57 false /54 {} >>", black("/5 (Anon 1)"))).1, Paint::None);
        // A stroke whose colour can't be read paints nothing, pattern or not, as before.
        assert_eq!(paints("/6 << /57 true /54 << /0 << /0 9 /1 [ 1.0 ] >> /5 (Anon 1) >> >>").1, Paint::None);
        for other in ["", "/5 (Anon 2)", "/5 (Solid)", "/5 ()", "/5 /Anon", "/5 1", "/5 [ (Anon 1) ]", "/5 << /0 (Anon 1) >>", "/5 true"] {
            assert_eq!(fill(other), (black_paint.clone(), Paint::None), "{other}");
        }
        // A text space the pattern can't be placed in keeps the colour.
        let run = read(format!("/6 << /53 {} >>", black("/5 (Anon 1)")).as_bytes()).unwrap();
        for to_text in [
            Affine::new([1e308, 0.0, 0.0, 1e308, 0.0, 0.0]),
            // The numbers are finite and the determinant isn't.
            Affine::new([1e200, 0.0, 0.0, 1e200, 0.0, 0.0]),
            Affine::new([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]),
            Affine::new([5e-7, 0.0, 0.0, 5e-7, 0.0, 0.0]),
        ] {
            assert_eq!(char_style(&texts.style(Some(&run)), 1.0, to_text).fill, black_paint.clone(), "{to_text:?}");
        }
    }

    /// A pattern whose matrix flattens its tile to a line stays flat in turned type, whose matrix would
    /// round the line to a thin sliver.
    #[test]
    fn a_pattern_flattened_to_a_line_stays_flat_in_turned_type() {
        // GUARDS: the characters took the black of key 0.
        let line = Paint::Pattern { pattern: "Dots".into(), xf: Affine::new([0.3, 0.7, 0.6, 1.4, 10.0, 20.0]) };
        let texts = patterned_texts().with_paints(HashMap::from([("Anon 1".to_string(), type_paint(line))]));
        let run = "/6 << /53 << /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >> >>";
        let run = read(run.as_bytes()).unwrap();
        for turn in [0.0, 0.1, 0.5, 1.0, 2.0] {
            let fill = char_style(&texts.style(Some(&run)), 1.0, Affine::rotate(turn)).fill;
            let Paint::Pattern { pattern, xf } = &fill else { panic!("{turn}: {fill:?}") };
            assert_eq!(pattern, "Dots");
            assert!(xf.determinant() == 0.0, "{turn}: {xf:?}");
            let want = Affine::rotate(turn) * craft_geom::Point::new(10.0, 20.0);
            assert!((*xf * craft_geom::Point::ZERO - want).hypot() < 1e-9, "{turn}: {xf:?}");
        }
    }

    /// A named character style leaves out a fill that is a pattern, which it has no place for. Whether
    /// the pattern places is told at the size of the page, as for a run: one too small for the art's
    /// size is a pattern on a page ten times as large, and the color of the fill without it.
    #[test]
    fn a_named_styles_tiny_pattern_is_told_at_the_size_of_the_page() {
        let tiny = Paint::Pattern { pattern: "Dots".into(), xf: Affine::scale(5e-7) };
        let sheet = "/0 (Dotted) /6 << /1 8 /53 << /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >> >>";
        let texts = Texts {
            char_sheets: vec![read(sheet.as_bytes()).unwrap()],
            char_style_names: vec![Some("Dotted".to_string())],
            ..patterned_texts().with_paints(HashMap::from([("Anon 1".to_string(), type_paint(tiny))]))
        };
        for (scale, has_fill) in [(1.0, true), (10.0, false)] {
            let defs = texts.character_style_defs(scale, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(defs.len(), 1, "{scale}");
            assert_eq!(defs[0].attrs.get("size").and_then(serde_json::Value::as_f64), Some(8.0 * scale), "{scale}");
            assert_eq!(defs[0].attrs.contains_key("fill"), has_fill, "{scale}: {:?}", defs[0].attrs);
        }
    }

    /// A run whose fill is on without a paint that can be read is filled with the document's black.
    /// A paint that is read keeps its colour, and a fill that is off stays off.
    #[test]
    fn a_fill_without_a_paint_takes_the_documents_black() {
        let ink = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let texts = patterned_texts().with_default_black(ink);
        let fill = |run: &str| texts.style(Some(&read(run.as_bytes()).unwrap())).fill;
        assert_eq!(fill("/0 1"), Some(ink));
        assert_eq!(fill("/6 << /53 << /0 << /0 9 /1 [ 1.0 ] >> >> >>"), Some(ink));
        assert_eq!(fill("/6 << /53 << /0 << /0 1 /1 [ 1.0 0.0 0.0 0.0 ] >> >> >>"), Some(Color::BLACK));
        assert_eq!(fill("/6 << /56 false >>"), None);
    }

    /// A run whose art style paints with a colour linked to a swatch takes that paint, the swatch
    /// and its tint, in place of the process values key 0 keeps for it; a fill or stroke that is
    /// off stays off.
    #[test]
    fn a_run_painted_by_a_swatch_colours_art_style_takes_the_swatch() {
        // GUARDS: type in a spot ink came in as the process colour key 0 keeps for it.
        let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0).tinted(0.5), swatch: Some("Red Ink".into()), tint: 0.5 };
        let texts = patterned_texts().with_paints(HashMap::from([("Anon 1".to_string(), type_paint(ink.clone()))]));
        let paints = |run: &str| {
            let s = char_style(&texts.style(Some(&read(run.as_bytes()).unwrap())), 1.0, Affine::IDENTITY);
            (s.fill, s.stroke)
        };
        let red = |style: &str| format!("<< /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 .5 .5 0.0 ] >> {style} >>");
        let process = Paint::solid(Color::cmyk(0.0, 0.5, 0.5, 0.0));
        assert_eq!(paints(&format!("/6 << /53 {} >>", red("/5 (Anon 1)"))), (ink.clone(), Paint::None));
        assert_eq!(paints(&format!("/6 << /53 {} /57 true /54 {} >>", red(""), red("/5 (Anon 1)"))), (process, ink));
        assert_eq!(paints(&format!("/6 << /56 false /53 {} /54 {} >>", red("/5 (Anon 1)"), red("/5 (Anon 1)"))), (Paint::None, Paint::None));
    }

    /// A run's pattern goes from art space where the type's own place goes, onto a document, one at
    /// ten times the art's size and a symbol's space (whose art has its own axes), whatever the
    /// type's own text space: turned and moved point type, and area type, whose text space is the
    /// document's.
    #[test]
    fn a_runs_pattern_goes_where_the_types_place_goes() {
        let frames = [
            FrameKind::Point([0.0, 1.0, -1.0, 0.0, 30.0, 40.0]),
            FrameKind::Point([2.0, 0.0, 0.0, 2.0, -7.0, 3.0]),
            FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX),
        ];
        let maps = [
            Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]),
            Affine::new([10.0, 0.0, 0.0, -10.0, 0.0, 1000.0]),
            Affine::new([1.0, 0.0, 0.0, -1.0, 8141.5, 8241.5]),
        ];
        for (to_doc, frame) in maps.iter().flat_map(|m| frames.iter().map(move |f| (*m, f))) {
            let mut st = story("type", &[0.0], &Para::default());
            st.frames = vec![frame.clone()];
            st.runs[0].1.fill_paint = Some(type_paint(dots_at((10.0, 20.0))));
            st.runs[0].1.stroke = Some(Color::BLACK);
            st.runs[0].1.stroke_paint = Some(type_paint(dots_at((-3.0, 8.0))));
            let node = st.node(NodeId(1), 0, (0.0, 0.0), to_doc).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not type") };
            for (paint, at) in [(&t.runs[0].style.fill, Point::new(10.0, 20.0)), (&t.runs[0].style.stroke, Point::new(-3.0, 8.0))] {
                let Paint::Pattern { pattern, xf } = paint else { panic!("{paint:?}") };
                assert_eq!(pattern, "Dots");
                // The tile's corner and a point on each of its axes, for its turn and scale too.
                for tile in [Point::ZERO, Point::new(1.0, 0.0), Point::new(0.0, 1.0)] {
                    let (got, want) = (t.xf * *xf * tile, to_doc * (at + tile.to_vec2()));
                    assert!((got - want).hypot() < 1e-6, "{to_doc:?}, {frame:?}, {tile:?}: {got:?} for {want:?}");
                }
            }
        }
    }

    /// A run's gradient, named by key 5 of its paint, goes from art space onto the document whatever
    /// the type's own text space, as [`a_runs_pattern_goes_where_the_types_place_goes`] checks for a
    /// pattern; a text space it can't be placed in keeps the colour of key 0.
    #[test]
    fn a_runs_gradient_stays_where_the_document_has_it() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let (from, to) = (Point::new(10.0, 20.0), Point::new(40.0, 60.0));
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let geom = GradientGeom { start: from, end: to, aspect: 1.0, focal: None };
        let graded = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
        let texts = patterned_texts().with_paints(HashMap::from([("Anon 1".to_string(), type_paint(graded))]));
        let run = read(b"/6 << /53 << /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >> >>").unwrap();
        let to_doc = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        for frame in [
            FrameKind::Point([0.0, 1.0, -1.0, 0.0, 30.0, 40.0]),
            FrameKind::Point([2.0, 0.0, 0.0, 2.0, -7.0, 3.0]),
            FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX),
        ] {
            let mut st = story("type", &[0.0], &Para::default());
            st.frames = vec![frame.clone()];
            st.runs[0].1 = texts.style(Some(&run));
            let node = st.node(NodeId(1), 0, (0.0, 0.0), to_doc).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not type") };
            let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
            let placed = g.geom.unwrap();
            for (at, want) in [(placed.start, from), (placed.end, to)] {
                assert!((t.xf * at - to_doc * want).hypot() < 1e-9, "{frame:?}: {at:?}");
            }
        }
        // The empty frame of a blank story keeps the gradient as type does, and both keep another paint.
        let mut st = story("type", &[0.0], &Para::default());
        let stroke_paint = Some(type_paint(dots_at((1.0, 2.0))));
        st.runs[0].1 = Style { stroke: Some(Color::BLACK), stroke_paint, ..texts.style(Some(&run)) };
        let mut blank = story("   ", &[0.0], &Para::default());
        blank.frames = vec![FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX)];
        blank.runs[0].1 = st.runs[0].1.clone();
        let made = [st.node(NodeId(1), 0, (0.0, 0.0), to_doc), blank.blank_frame_node(NodeId(1), 0, (0.0, 0.0), to_doc)];
        for node in made {
            let Some(NodeKind::Text(t)) = node.map(|n| n.kind) else { panic!("not type") };
            let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
            assert!((t.xf * g.geom.unwrap().start - to_doc * from).hypot() < 1e-9, "{:?}", g.geom);
            assert!(matches!(&t.runs[0].style.stroke, Paint::Pattern { pattern, .. } if pattern == "Dots"), "{:?}", t.runs[0].style.stroke);
        }
        let unplaceable = Affine::new([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(char_style(&texts.style(Some(&run)), 1.0, unplaceable).fill, Paint::solid(Color::gray(1.0)));
    }

    /// A named character style leaves out a fill or stroke that is a pattern or gradient, whose place
    /// only a run has, and asks for no copy of a gradient. It keeps a swatch's color, and a fill that
    /// is off stays off.
    #[test]
    fn a_named_character_style_leaves_out_patterns_and_gradients() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let geom = GradientGeom { start: Point::ZERO, end: Point::new(40.0, 0.0), aspect: 1.0, focal: None };
        let graded = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
        let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Red Ink".into()), tint: 1.0 };
        let graded = TypePaint::of(graded, 0);
        let paints = [("Dots", type_paint(dots_at((1.0, 2.0)))), ("Ramp", graded.clone()), ("Ink", type_paint(ink.clone()))];
        let texts = patterned_texts().with_paints(paints.map(|(name, p)| (name.to_string(), p)).into());
        let black = |style: &str| format!("<< /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 ({style}) >>");
        let attrs = |features: &str| {
            let char_sheets = vec![read(b"/0 (Normal)").unwrap(), read(format!("/0 (Title) /5 0 /6 << {features} >>").as_bytes()).unwrap()];
            let char_style_names = style_names(&char_sheets, NORMAL_CHAR_STYLE);
            let defs = Texts { char_sheets, char_style_names, paints: texts.paints.clone(), ..patterned_texts() }.character_style_defs(
                1.0,
                &HashMap::new(),
                &HashMap::new(),
                1.0,
                false,
                &mut vec![],
            );
            assert_eq!(defs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Title"]);
            (defs[0].attrs.get("fill").cloned(), defs[0].attrs.get("stroke").cloned())
        };
        for name in ["Dots", "Ramp"] {
            assert_eq!(attrs(&format!("/53 {} /57 true /54 {}", black(name), black("Ink"))), (None, Some(serde_json::json!(ink))), "{name}");
            assert_eq!(attrs(&format!("/53 {} /57 true /54 {}", black("Ink"), black(name))), (Some(serde_json::json!(ink)), None), "{name}");
            assert_eq!(attrs(&format!("/56 false /53 {}", black(name))).0, Some(serde_json::json!(Paint::None)), "{name}");
        }
        assert!(!graded.left_out(), "a style asks for no copy of a gradient");
        let dots = TypePaint::of(dots_at((1.0, 2.0)), 0);
        let paints = HashMap::from([("Dots".to_string(), dots.clone())]);
        // The first sheet is the Normal style's, whatever its name.
        let title = format!("/0 (Title) /6 << /53 {} >>", black("Dots"));
        let char_sheets = vec![read(b"/0 (Normal)").unwrap(), read(title.as_bytes()).unwrap()];
        let char_style_names = style_names(&char_sheets, NORMAL_CHAR_STYLE);
        let texts = Texts { char_sheets, char_style_names, paints, ..patterned_texts() };
        let defs = texts.character_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
        assert_eq!(defs.len(), 1);
        assert!(!dots.left_out(), "nor of a pattern");
    }

    /// A named character style asks for a copy of a swatch link that it, or a style it is based on,
    /// sets, and for none that it only has from the defaults and so leaves out of its definition.
    #[test]
    fn a_named_character_style_takes_no_room_for_paints_it_doesnt_set() {
        let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Red Ink".into()), tint: 1.0 };
        let red = "<< /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Ink) >>";
        // The styles Plain, Inked and one based on Inked; the first sheet has the link on both paints.
        let sheets = [
            format!("/0 (Normal) /6 << /53 {red} /57 true /54 {red} >>"),
            "/0 (Plain) /6 << /1 18 >>".to_string(),
            format!("/0 (Inked) /6 << /53 {red} >>"),
            "/0 (Based) /5 2 /6 << /1 18 >>".to_string(),
        ];
        let left_out = |style: usize| {
            let paint = TypePaint::of(ink.clone(), 0);
            let char_sheets: Vec<Val> = sheets.iter().map(|s| read(s.as_bytes()).unwrap()).collect();
            // Only the style asked about has a name, so only it is defined.
            let char_style_names = (0..sheets.len()).map(|i| (i == style).then(|| "Style".to_string())).collect();
            let texts = Texts { char_sheets, char_style_names, ..patterned_texts() }.with_paints(HashMap::from([("Ink".to_string(), paint)]));
            let defs = texts.character_style_defs(1.0, &HashMap::new(), &HashMap::new(), 1.0, false, &mut vec![]);
            assert_eq!(defs.len(), 1);
            let mut notes = vec![];
            texts.note_paints_left_out(&mut notes);
            texts.note_paints_left_out(&mut notes);
            (defs[0].attrs.contains_key("fill"), notes.len())
        };
        assert_eq!([1, 2, 3].map(left_out), [(false, 0), (true, 1), (true, 1)]);
    }

    /// The later frames of a thread hold no text, so making them takes no copy of a pattern or of a
    /// swatch's name from the file's room: with room for one copy, the frame that holds the story
    /// gets the paint after ten others were made.
    #[test]
    fn the_later_frames_of_a_thread_take_no_room_for_their_paints() {
        let ink = Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Ink!".into()), tint: 1.0 };
        for paint in [dots_at((10.0, 20.0)), ink] {
            let one = TypePaint::of(paint.clone(), 4);
            let mut st = story("type", &[0.0], &Para::default());
            st.frames = vec![FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX); 11];
            st.runs[0].1.fill_paint = Some(one.clone());
            let fill = |frame: usize| {
                let Some(NodeKind::Text(t)) = st.node(NodeId(1), frame, (0.0, 0.0), Affine::IDENTITY).map(|n| n.kind) else {
                    panic!("frame {frame}")
                };
                t.runs[0].style.fill.clone()
            };
            for frame in 1..11 {
                assert!(matches!(fill(frame), Paint::Solid { swatch: None, .. }), "frame {frame} of {paint:?}");
            }
            assert_eq!(fill(0), paint);
            assert!(!one.left_out(), "{paint:?}");
            // A blank story's later frame, which can be left alone in the document, keeps its paint.
            let mut blank = story("   ", &[0.0], &Para::default());
            blank.frames = st.frames.clone();
            blank.runs[0].1.fill_paint = Some(type_paint(paint.clone()));
            let Some(NodeKind::Text(t)) = blank.blank_frame_node(NodeId(1), 1, (0.0, 0.0), Affine::IDENTITY).map(|n| n.kind) else {
                panic!("a blank frame")
            };
            assert_eq!(t.runs[0].style.fill, paint);
        }
    }

    /// The runs read from a file share the paint of the style they name, and the text objects made
    /// from all its stories take no more room for their copies than the file has: past it, the runs
    /// keep the colour of key 0, which the stories say. A run that isn't in a text object, a kerned
    /// piece of a run and a fill that is off count for what they take: nothing, a copy and nothing.
    #[test]
    fn copies_of_a_gradient_for_many_runs_are_held_to_the_files_room() {
        // GUARDS: a small file can name one gradient of many stops from many runs, and a copy for
        // each run takes memory by the product of the two.
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let stops = (0..256u16).map(|i| GradientStop::new(f32::from(i) / 255.0, Color::gray(f32::from(i % 2)))).collect();
        let geom = GradientGeom { start: Point::ZERO, end: Point::new(100.0, 0.0), aspect: 1.0, focal: None };
        let graded = GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) };
        let size = crate::import::ai::gradient_size(&graded);
        assert!(size >= 256 * size_of::<GradientStop>(), "each stop counts: {size}");
        let paint = TypePaint::of(Paint::Gradient(Box::new(graded)), 5 * size + size / 2);
        let texts = patterned_texts().with_paints(HashMap::from([("Anon 1".to_string(), paint.clone())]));
        let run = |more: &str| read(format!("/6 << /53 << /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >> {more} >>").as_bytes()).unwrap();
        let (named, off) = (run(""), run("/56 false"));
        let mut st = story(&"a".repeat(100), &[0.0], &Para::default());
        st.runs = (0..200).map(|k| (1, texts.style(Some(if k == 0 { &off } else { &named })))).collect();
        let shared = st.runs.iter().filter(|(_, s)| s.fill_paint.as_ref().is_some_and(|p| Arc::ptr_eq(p, &paint))).count();
        assert_eq!(shared, 200, "every run shares the paint");
        let fills = |st: &Story| -> Vec<bool> {
            let Some(NodeKind::Text(t)) = st.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).map(|n| n.kind) else { panic!("not type") };
            let graded = |f: &Paint| match f {
                Paint::Gradient(g) => {
                    assert_eq!(g.gradient.stops.len(), 256);
                    true
                }
                Paint::Solid { color, .. } => {
                    assert_eq!(*color, Color::gray(1.0));
                    false
                }
                other => panic!("{other:?}"),
            };
            t.runs.iter().filter(|r| r.style.fill != Paint::None).map(|r| graded(&r.style.fill)).collect()
        };
        // A run of two characters kerned apart is two text runs.
        let mut kerned = story("ab", &[0.0], &Para::default());
        kerned.runs = vec![(2, texts.style(Some(&named)))];
        kerned.kerns = vec![(1, Some(50.0)), (1, None)];
        // The later frames of its thread, which hold no text, count for nothing.
        kerned.frames = vec![FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX); 10];
        for frame in 1..10 {
            assert!(kerned.node(NodeId(1), frame, (0.0, 0.0), Affine::IDENTITY).is_some(), "frame {frame}");
        }
        assert_eq!(fills(&kerned), [true; 2]);
        assert!(!kerned.paints_left_out());
        let many = fills(&st);
        assert_eq!(many.len(), 99);
        assert_eq!(many.iter().filter(|g| **g).count(), 3, "what the other story left of the room");
        assert_eq!(many[..3], [true; 3]);
        assert!(st.paints_left_out() && kerned.paints_left_out());
        assert_eq!(fills(&kerned), [false; 2]);
    }

    /// Key 8 of a story's text is its manual kerning: runs of characters (key 1), each with its
    /// value (key 0 of key 0, thousandths of an em) or empty where the automatic kerning applies.
    /// Each character with a value takes it as the space after it, across the story's style runs;
    /// a value that can't be read keeps the automatic kerning, and a run whose length can't be read
    /// ends the reading there. In users' files a heading's first pair is kerned by -140 and the
    /// letters of a line by 20 to 220, and the page draws those gaps that much tighter or wider.
    #[test]
    fn a_story_keeps_its_manual_kerning() {
        // "Wave" at 20 points and a Horizontal Scale of 50%, then " tea" at 10 points.
        let styles: &[u8] = b"/6 << /0 [ << /0 << /0 << /6 << /1 20.0 /6 0.5 >> >> >> /1 4 >> << /0 << /0 << /6 << /1 10.0 >> >> >> /1 5 >> ] >>";
        let texts = |kerns: &[u8]| Texts {
            stories: vec![read(&[b"/0 << /0 (Wave tea\r) ", styles, b" ", kerns, b" >> /1 << /0 [ << /0 0 >> ] >>"].concat()).unwrap()],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![read(b"/0 << /0 [ 0 0 ] /2 << /0 0 >> >>").unwrap()],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let text = |kerns: &[u8]| -> TextObject {
            let node = texts(kerns).story(0).unwrap().node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("type") };
            *t
        };
        let runs = |kerns: &[u8]| -> Vec<(String, f64, Option<f64>)> {
            text(kerns).runs.iter().map(|r| (r.text.clone(), r.style.size, r.style.kerning)).collect()
        };
        let run = |text: &str, size: f64, kerning: Option<f64>| (text.to_string(), size, kerning);
        // "W" -140, "av" none, "e t" 80 across the style runs, "e" a value that can't be read, "a" none.
        let kerned: &[u8] = b"/8 << /0 [ << /0 << /0 -140 >> /1 1 >> << /0 << >> /1 2 >> << /0 << /0 80 >> /1 3 >> \
            << /0 << /0 (x) >> /1 1 >> << /0 << >> /1 2 >> ] >>";
        assert_eq!(
            runs(kerned),
            [run("W", 20.0, Some(-140.0)), run("av", 20.0, None), run("e", 20.0, Some(80.0)), run(" t", 10.0, Some(80.0)), run("ea", 10.0, None)]
        );
        // Without the key, or with no value in it, the style runs stay as they are.
        let plain = [run("Wave", 20.0, None), run(" tea", 10.0, None)];
        assert_eq!(runs(b""), plain);
        assert_eq!(runs(b"/8 << /0 [ << /0 << >> /1 9 >> ] >>"), plain);
        // Values out of range keep the automatic kerning, and a length that can't be read ends the runs.
        let out_of_range: &[u8] = b"/8 << /0 [ << /0 << /0 1e9 >> /1 1 >> << /0 << /0 NaN >> /1 1 >> << /0 << /0 60 >> /1 1 >> ] >>";
        assert_eq!(runs(out_of_range)[..2], [run("Wa", 20.0, None), run("v", 20.0, Some(60.0))]);
        for bad in [b"-1".as_slice(), b"1.5", b"(1)", b"NaN"] {
            let k = [b"/8 << /0 [ << /0 << /0 60 >> /1 1 >> << /0 << /0 60 >> /1 ".as_slice(), bad, b" >> << /0 << /0 60 >> /1 2 >> ] >>"].concat();
            assert_eq!(runs(&k), [run("W", 20.0, Some(60.0)), run("ave", 20.0, None), run(" tea", 10.0, None)], "{}", String::from_utf8_lossy(bad));
        }
        // Laid out, the space after "W" is 140 thousandths of the em tighter than with a value of
        // 0, of the em as the run's Horizontal Scale (50%) draws it.
        let db = vectorcraft_text::FontDb::global();
        let gap = |t: &TextObject| {
            let laid = vectorcraft_text::layout(db, t);
            laid.glyphs[1].origin.x - laid.glyphs[0].origin.x
        };
        let (with, zero) = (gap(&text(kerned)), gap(&text(b"/8 << /0 [ << /0 << /0 0 >> /1 1 >> ] >>")));
        assert!((zero - with - 0.14 * 20.0 * 0.5).abs() < 1e-6, "{with} {zero}");
    }

    /// Key 11 of a character style is its automatic kerning: 0 none, 1 the font's own, 2 optical,
    /// from the run, its character style and the styles that is based on, `[Normal Character
    /// Style]`, then the document's defaults. Any other value, or no key, is the font's own.
    #[test]
    fn a_run_keeps_its_automatic_kerning() {
        let texts = |defaults: &[u8], normal: &[u8]| Texts {
            stories: vec![],
            fonts: vec![],
            defaults: read(defaults).unwrap(),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![
                read(&[&b"/0 ([Normal Character Style]) /6 << "[..], normal, b" >>"].concat()).unwrap(),
                read(b"/0 (Base) /6 << /11 0 >>").unwrap(),
                read(b"/0 (Based) /5 1 /6 << >>").unwrap(),
            ],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        // The kerning value and Optical of the style's characters.
        let kerning = |defaults: &[u8], normal: &[u8], run: &[u8]| {
            let s = char_style(&texts(defaults, normal).style(Some(&read(run).unwrap())), 1.0, Affine::IDENTITY);
            (s.kerning, s.optical_kerning)
        };
        let (off, metrics, optical) = ((Some(0.0), false), (None, false), (None, true));
        assert_eq!(kerning(b"/0 0", b"", b"/6 << /11 0 >>"), off, "the run's own");
        assert_eq!(kerning(b"/0 0", b"", b"/6 << /11 2 >>"), optical, "optical");
        assert_eq!(kerning(b"/0 0", b"", b"/5 2 /6 << >>"), off, "the style its style is based on");
        assert_eq!(kerning(b"/11 0", b"", b"/5 2 /6 << /11 1 >>"), metrics, "the run's own 1 wins");
        assert_eq!(kerning(b"/11 0", b"/11 1", b"/6 << >>"), metrics, "Normal before the document's");
        assert_eq!(kerning(b"/11 0", b"", b"/6 << >>"), off, "the document's");
        assert_eq!(kerning(b"/0 0", b"", b"/6 << >>"), metrics, "no key");
        for bad in [&b"3"[..], b"-1", b"0.5", b"(0)", b"false", b"[ 0 ]", b"NaN"] {
            let run = [&b"/5 2 /6 << /11 "[..], bad, b" >>"].concat();
            assert_eq!(kerning(b"/0 0", b"", &run), metrics, "{}", String::from_utf8_lossy(bad));
        }
    }

    /// Type whose style turns the automatic kerning off is spaced by the characters' own widths, and
    /// a manual value on some of its characters is theirs alone.
    #[test]
    fn a_story_with_the_automatic_kerning_off_is_spaced_by_its_widths() {
        // GUARDS: key 11 wasn't read, so the font's kerning drew such type tighter than its page.
        let text = |style: &str, kerns: &str| -> TextObject {
            let story = format!(
                "/0 << /0 (AVAV\r) /6 << /0 [ << /0 << /0 << /6 << /1 60.0 {style} >> >> >> /1 5 >> ] >> {kerns} >> /1 << /0 [ << /0 0 >> ] >>"
            );
            let texts = Texts {
                stories: vec![read(story.as_bytes()).unwrap()],
                fonts: vec![],
                defaults: Val::Dict(BTreeMap::new()),
                para_defaults: Val::Dict(BTreeMap::new()),
                char_sheets: vec![],
                char_style_names: vec![],
                para_sheets: vec![],
                para_style_names: vec![],
                frames: vec![read(b"/0 << /0 [ 0 0 ] /2 << /0 0 >> >>").unwrap()],
                paints: HashMap::new(),
                default_black: Color::BLACK,
                kinsoku_sets: vec![],
                mojikumi_sets: vec![],
                scripts: Scripts::default(),
            };
            let node = texts.story(0).unwrap().node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("type") };
            *t
        };
        let db = vectorcraft_text::FontDb::global();
        // The spaces from each letter's start to the next one's.
        let gaps =
            |t: &TextObject| -> Vec<f64> { vectorcraft_text::layout(db, t).glyphs.windows(2).map(|g| g[1].origin.x - g[0].origin.x).collect() };
        let width = |c: &str| {
            let style = CharStyle { size: 60.0, ..CharStyle::default() };
            vectorcraft_text::layout(db, &TextObject::point(Point::ZERO, c, style)).glyphs[0].advance
        };
        let (a, v) = (width("A"), width("V"));
        let near = |got: &[f64], want: [f64; 3]| got.len() == 3 && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6);
        let off = gaps(&text("/11 0", ""));
        assert!(near(&off, [a, v, a]), "{off:?} for widths {a} {v}");
        // With the font's kerning the pairs are tighter.
        let on = gaps(&text("/11 1", ""));
        assert!(on.len() == 3 && on.iter().zip(&off).all(|(on, off)| on < off), "{on:?} {off:?}");
        // "A" kerned by 100, the rest without a value: only the first space changes.
        let one = text("/11 0", "/8 << /0 [ << /0 << /0 100 >> /1 1 >> << /0 << >> /1 4 >> ] >>");
        let runs: Vec<_> = one.runs.iter().map(|r| (r.text.as_str(), r.style.kerning)).collect();
        assert_eq!(runs, [("A", Some(100.0)), ("VAV", Some(0.0))]);
        let one = gaps(&one);
        assert!(near(&one, [a + 6.0, v, a]), "{one:?} for widths {a} {v}");
        // A manual value takes the place of the optical kerning too.
        let optical = text("/11 2", "/8 << /0 [ << /0 << /0 100 >> /1 1 >> ] >>");
        let runs: Vec<_> = optical.runs.iter().map(|r| (r.text.as_str(), r.style.kerning, r.style.optical_kerning)).collect();
        assert_eq!(runs, [("A", Some(100.0), true), ("VAV", None, true)]);
        let first = gaps(&optical).first().copied();
        assert!(first.is_some_and(|gap| (gap - a - 6.0).abs() < 1e-6), "{first:?} for a width of {a}");
        // A manual value that can't be read keeps the style's kerning.
        for bad in ["(x)", "1e9", "NaN"] {
            let kept = text("/11 0", &format!("/8 << /0 [ << /0 << /0 {bad} >> /1 1 >> << /0 << /0 100 >> /1 1 >> ] >>"));
            let runs: Vec<_> = kept.runs.iter().map(|r| (r.text.as_str(), r.style.kerning)).collect();
            assert_eq!(runs, [("A", Some(0.0)), ("V", Some(100.0)), ("AV", Some(0.0))], "{bad}");
        }
    }

    /// Past [`MAX_KERN_RUNS`] runs of manual kerning the characters keep their style's kerning, so a
    /// story makes no more text runs of its kerning than that.
    #[test]
    fn manual_kerning_reads_at_most_its_limit_of_runs() {
        let dict = |entries: Vec<(&str, Val)>| Val::Dict(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        // One character each, the values alternating, so no two neighbouring runs are one.
        let run = |i: usize| dict(vec![("0", dict(vec![("0", Val::Num(if i.is_multiple_of(2) { 10.0 } else { 20.0 }))])), ("1", Val::Num(1.0))]);
        let list = dict(vec![("0", Val::List((0..MAX_KERN_RUNS + 2).map(run).collect()))]);
        let kerns = manual_kerning(Some(&list));
        assert_eq!(kerns.len(), MAX_KERN_RUNS);
        assert_eq!(kerns.iter().map(|(n, _)| n).sum::<usize>(), MAX_KERN_RUNS);
        assert_eq!(kerns.last(), Some(&(1, Some(20.0))));
    }

    /// A right-to-left paragraph is laid out right to left even when it has no right-to-left
    /// letters (a dimension's label " 120.5 mm " reads "mm 120.5"); a left-to-right one, or one
    /// that doesn't say, goes by its letters.
    #[test]
    fn right_to_left_paragraphs_set_their_direction() {
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: read(b"/33 1").unwrap(),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        let direction = |own: &[u8]| para_style(&texts.para(Some(&read(&[b"/5 << ", own, b" >>"].concat()).unwrap())), 1.0).direction;
        assert_eq!(direction(b"/0 2"), Some(ParaDirection::RightToLeft), "from the document's defaults");
        assert_eq!(direction(b"/0 2 /33 0"), None, "the paragraph's own");
        let plain = Texts { para_defaults: Val::Dict(BTreeMap::new()), ..texts };
        assert_eq!(para_style(&plain.para(None), 1.0).direction, None);
    }

    #[test]
    fn values_read_nested_dictionaries_lists_and_utf16_strings() {
        let v = read(b" /1 << /0 [ 1 2.5 -3 ] /2 (\xfe\xff\x00h\x00i) /3 true /99 /Name >> /0 (a\\)b\\n)").unwrap();
        let one = v.get("1").unwrap();
        assert_eq!(one.get("0").unwrap().nums(), Some(vec![1.0, 2.5, -3.0]));
        assert_eq!(one.get("2").unwrap().str(), Some("hi"));
        assert_eq!(one.get("3"), Some(&Val::Bool(true)));
        assert!(one.is_node("Name"));
        assert_eq!(v.get("0").unwrap().str(), Some("a)b\n"));
    }

    /// The canvas's centre comes from the `/RulerOrigin` entry of the text document's own dictionary, else from the
    /// template box.
    #[test]
    fn the_canvas_centre_is_the_text_documents_own_when_it_gives_one() {
        let section =
            |entry: &str| format!("%AI11_BeginTextDocument\r/AI11TextDocument : /ASCII85Decode ,\r%zz~>\r{entry};\r%AI11_EndTextDocument\r");
        let template = Some([90.0, 40.0, 110.0, 60.0]);
        let center = |data: &str| type_center(data.as_bytes(), template);
        let own = section("7591 8251.25 /RulerOrigin ,\r");
        assert_eq!(center(&own), Some((600.5, 59.75)));
        assert_eq!(type_center(own.as_bytes(), None), Some((600.5, 59.75)), "a file without a template box");
        for same in [
            "%_7591 8251.25 /RulerOrigin ,\r",
            "7591 8251.25\r% a comment\r/RulerOrigin ,\r",
            "/Nested : 1 /Value , ; /Other ,\r7591 8251.25 /RulerOrigin ,\r",
            "7591 8251.25 /RulerOrigin ",
        ] {
            assert_eq!(center(&section(same)), Some((600.5, 59.75)), "{same}");
        }
        let of_another = section("") + "7591 8251 /RulerOrigin ,\r";
        let after_the_dictionary = section(";\r7591 8251 /RulerOrigin ,\r");
        let after_the_section = section("").replace(";\r", "") + "7591 8251 /RulerOrigin ,\r";
        let before_another = section("").replace(";\r%AI11_EndTextDocument\r", "") + &own;
        for bad in [
            after_the_section,
            section("7591 8251 /RulerOrigin\r").replace(";\r", ""),
            section("/Nested : 7591 8251 /RulerOrigin , ;\r"),
            section("[ 7591 8251 /RulerOrigin ] /Other ,\r"),
            section("7591 8251 /RulerOrigin /Other ,\r"),
            section("1 7591 8251 /RulerOrigin ,\r"),
            section("% 7591 8251 /RulerOrigin ,\r"),
            section(""),
            section("8251 /RulerOrigin ,\r"),
            section("x 8251 /RulerOrigin ,\r"),
            section("7591 inf /RulerOrigin ,\r"),
            section("7591 8000000 /RulerOrigin ,\r"),
            section("-8000000 8251 /RulerOrigin ,\r"),
            before_another,
            of_another,
            after_the_dictionary,
            String::new(),
        ] {
            assert_eq!(center(&bad), Some((100.0, 50.0)), "{bad}");
        }
        assert_eq!(type_center(b"", None), None);
    }

    /// The text document's data and what follows it come from one section: not from data between two sections, and
    /// not from the next section when the data has no end in its own.
    #[test]
    fn the_text_documents_data_stays_in_its_section() {
        let legacy = "%AI11_BeginTextDocument\r/ArtLegacyText : /Data ,\r%yy~>\r;\r%AI11_EndTextDocument\r";
        let between = "/Binary : /ASCII85Decode ,\r%xx~>\r;\r";
        let unended = "%AI11_BeginTextDocument\r/AI11TextDocument : /ASCII85Decode ,\r%yy\r;\r%AI11_EndTextDocument\r";
        let own = "%AI11_BeginTextDocument\r/AI11TextDocument : /ASCII85Decode ,\r%zz~>\r7591 8251.25 /RulerOrigin ,\r;\r%AI11_EndTextDocument\r";
        let template = Some([90.0, 40.0, 110.0, 60.0]);
        let not_closed = |section: &str| section.replace("%AI11_EndTextDocument\r", "");
        for (data, reads) in [
            (own.to_string(), true),
            (format!("{legacy}{own}"), true),
            (format!("{}{own}", not_closed(legacy)), true),
            (format!("{legacy}{between}{own}"), true),
            (format!("{legacy}{between}"), false),
            (format!("{unended}{own}"), false),
            (format!("{}{own}", not_closed(unended)), false),
        ] {
            let packed = packed_document(data.as_bytes()).map(|(packed, _)| packed);
            assert_eq!(packed, reads.then_some(&b" ,\r%zz~>"[..]), "{data}");
            let center = if reads { (600.5, 59.75) } else { (100.0, 50.0) };
            assert_eq!(type_center(data.as_bytes(), template), Some(center), "{data}");
        }
        // A marker's name further along a line, in a comment or a string, ends no section. Nor does a longer name.
        for (place, with) in [
            ("/AI11TextDocument", "%AI11_EndTextDocumentExtra\r/AI11TextDocument"),
            ("/AI11TextDocument", "%AI11_BeginTextDocumentExtra\r/AI11TextDocument"),
            ("/AI11TextDocument", "% See %AI11_EndTextDocument\r/AI11TextDocument"),
            ("/AI11TextDocument", "% See %AI11_BeginTextDocument\r/AI11TextDocument"),
            ("7591", "(%AI11_EndTextDocument) /Name ,\r7591"),
            // A string can hold the marker on a line of its own.
            ("7591", "(\r%AI11_EndTextDocument\r) /Name ,\r7591"),
            ("7591", "(\r%AI11_BeginTextDocument\r) /Name ,\r7591"),
        ] {
            let data = own.replacen(place, with, 1);
            assert_eq!(type_center(data.as_bytes(), template), Some((600.5, 59.75)), "{data}");
        }
    }

    #[test]
    fn damaged_documents_are_not_read() {
        for bad in [&b"/0 << /1"[..], b"/0 [ 1 2", b"/0 (abc", b"/0 nope", b"0 1"] {
            assert!(read(bad).is_none(), "{}", String::from_utf8_lossy(bad));
        }
        let deep = format!("/0 {}", "[".repeat(200));
        assert!(read(deep.as_bytes()).is_none());
        // Balanced nesting: 65 levels are read, and a 66th ends the parse.
        let nest = |open: &str, close: &str, n: usize| format!("/0 {}1{}", open.repeat(n), close.repeat(n));
        for (open, close) in [("<< /0 ", " >>"), ("[ ", " ]")] {
            assert!(read(nest(open, close, MAX_DEPTH + 1).as_bytes()).is_some(), "{open}nested {} levels", MAX_DEPTH + 1);
            assert!(read(nest(open, close, MAX_DEPTH + 2).as_bytes()).is_none(), "{open}nested {} levels", MAX_DEPTH + 2);
        }
    }

    /// A text document's frame on a path of `segments` (each `x0 y0 x1 y1 x2 y2 x3 y3`) with the
    /// range `range`, written by hand.
    fn on_path_frame(segments: &[[f64; 8]], range: [f64; 2]) -> Option<FrameKind> {
        on_path_frame_with(segments, range, "")
    }

    /// The same with `options` in the frame data too.
    fn on_path_frame_with(segments: &[[f64; 8]], range: [f64; 2], options: &str) -> Option<FrameKind> {
        let nums = |v: &[f64]| v.iter().map(|n| format!("{n}")).collect::<Vec<_>>().join(" ");
        let all: Vec<f64> = segments.iter().flatten().copied().collect();
        let doc = format!("/0 << /1 << /0 [ {} ] >> /2 << /0 2 /6 [ {} ] {options} >> >>", nums(&all), nums(&range));
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![read(doc.as_bytes()).unwrap()],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        texts.frame(0)
    }

    /// A circle of radius 100 round the origin in four cubics, from its right, closed.
    fn circle() -> Vec<[f64; 8]> {
        let k = 55.228475;
        vec![
            [100.0, 0.0, 100.0, k, k, 100.0, 0.0, 100.0],
            [0.0, 100.0, -k, 100.0, -100.0, k, -100.0, 0.0],
            [-100.0, 0.0, -100.0, -k, -k, -100.0, 0.0, -100.0],
            [0.0, -100.0, k, -100.0, 100.0, -k, 100.0, 0.0],
        ]
    }

    /// The text object of type `text` on `frame`, and how much of its path its brackets span.
    fn on_path(text: &str, frame: FrameKind) -> (TextObject, f64) {
        let mut st = story(text, &[0.0], &Para::default());
        st.frames = vec![frame];
        let node = st.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
        let NodeKind::Text(t) = node.kind else { panic!("not type") };
        let (a, b) = t.kind.path_span().unwrap();
        (*t, b - a)
    }

    /// How a path turns under a stretch of it: round a circle clockwise on the page (y down) by a
    /// full turn one way, drawn the other way round the other way; a straight line not at all; an S
    /// one way under its first half and the other under its second; a closed path's stretch past its
    /// start counted once; the corners at a stretch's brackets left out.
    #[test]
    fn a_path_turns_as_it_runs_under_a_stretch_of_it() {
        use std::f64::consts::{PI, TAU};
        let circle = |clockwise: bool| {
            let mut p = kurbo::Shape::to_path(&kurbo::Circle::new((0.0, 0.0), 50.0), 1e-3);
            if !clockwise {
                p = p.reverse_subpaths();
            }
            p
        };
        let (cw, ccw) = (circle(true), circle(false));
        let whole_cw = turn_under(&cw, 0.0, 1.0);
        assert!((whole_cw.abs() - TAU).abs() < 0.01, "{whole_cw}");
        assert!((turn_under(&ccw, 0.0, 1.0) + whole_cw).abs() < 0.01);
        // A quarter of it, and a quarter across its start, give or take a step of its flattened
        // outline (the turn is counted where the steps meet).
        let step = TAU / 16.0;
        assert!((turn_under(&cw, 0.25, 0.5) - whole_cw / 4.0).abs() < step, "{}", turn_under(&cw, 0.25, 0.5));
        assert!((turn_under(&cw, 0.875, 1.125) - whole_cw / 4.0).abs() < step, "{}", turn_under(&cw, 0.875, 1.125));
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        assert_eq!(turn_under(&line, 0.0, 1.0), 0.0);
        // An S: a half circle bending one way, then one bending the other.
        let mut s = BezPath::new();
        s.move_to((0.0, 0.0));
        kurbo::Arc::new((50.0, 0.0), (50.0, 50.0), PI, PI, 0.0).to_cubic_beziers(1e-3, |a, b, c| s.curve_to(a, b, c));
        kurbo::Arc::new((150.0, 0.0), (50.0, 50.0), PI, -PI, 0.0).to_cubic_beziers(1e-3, |a, b, c| s.curve_to(a, b, c));
        let (first, second) = (turn_under(&s, 0.0, 0.5), turn_under(&s, 0.5, 1.0));
        assert!(first.abs() > 3.0 && second.abs() > 3.0 && first.signum() != second.signum(), "{first} {second}");
        assert!(turn_under(&s, 0.0, 1.0).abs() < first.abs());
        // Nothing but a point has no turn.
        let mut dot = BezPath::new();
        dot.move_to((5.0, 5.0));
        assert_eq!(turn_under(&dot, 0.0, 1.0), 0.0);
        // A stretch that starts at a corner doesn't run round it: only the corner after it counts.
        let mut bent = BezPath::new();
        bent.move_to((0.0, 0.0));
        bent.line_to((100.0, 0.0));
        bent.line_to((100.0, 100.0));
        bent.line_to((160.0, 180.0));
        let after = -(0.6_f64.atan2(0.8));
        assert!((turn_under(&bent, 1.0 / 3.0, 1.0) - after).abs() < 1e-9, "{}", turn_under(&bent, 1.0 / 3.0, 1.0));
        assert!((turn_under(&bent, 0.0, 1.0) - (PI / 2.0 + after)).abs() < 1e-9);
        // A straight segment, a curve that turns the other way, and a short hook, with the brackets
        // on the anchors either side of the curve (the frame's range 1 to 2): only the curve's own
        // turn counts, not the corner at the start bracket, though the flattened curve runs a little
        // shorter than the lengths the brackets are placed by. The straight segment alone (0 to 1)
        // doesn't count the corner at its end bracket.
        let segments = [
            [0.0, 0.0, 0.0, 0.0, 100.0, 0.0, 100.0, 0.0],
            [100.0, 0.0, 100.0, 33.508036, 108.418879, 66.479039, 124.483488, 95.885108],
            [124.483488, 95.885108, 124.748267, 96.369783, 124.570006, 96.977336, 124.085331, 97.242116],
        ];
        let mut hooked = BezPath::new();
        hooked.move_to((0.0, 0.0));
        for g in &segments {
            hooked.curve_to((g[2], g[3]), (g[4], g[5]), (g[6], g[7]));
        }
        let [_, g, _] = segments;
        let mut curve = BezPath::new();
        curve.move_to((g[0], g[1]));
        curve.curve_to((g[2], g[3]), (g[4], g[5]), (g[6], g[7]));
        let alone = turn_under(&curve, 0.0, 1.0);
        let measure = |t: f64| length_fraction(&segments, t, (0.0, 0.0), Affine::IDENTITY);
        let (one, two) = (measure(1.0), measure(2.0));
        let on_curve = turn_under(&hooked, one, two);
        assert!(alone < -0.1 && (on_curve - alone).abs() < 0.01, "{on_curve} against {alone}");
        // A control: the shorter outline moves an end bracket back, away from its corner, so this
        // held before the outline was measured by the brackets' lengths too.
        assert!(turn_under(&hooked, 0.0, one).abs() < 1e-9, "{}", turn_under(&hooked, 0.0, one));
        // A bracket a ten-thousandth of a point short of a corner is on it; a hundredth short, it
        // runs round it.
        let at = |d: f64| (100.0 - d) / 300.0;
        assert!((turn_under(&bent, at(1e-4), 1.0) - after).abs() < 1e-9, "{}", turn_under(&bent, at(1e-4), 1.0));
        assert!((turn_under(&bent, at(1e-2), 1.0) - (PI / 2.0 + after)).abs() < 1e-9, "{}", turn_under(&bent, at(1e-2), 1.0));
    }

    #[test]
    fn shallow_curves_keep_their_turn_with_room_for_an_interior_point() {
        let mut cubic = BezPath::new();
        cubic.move_to((0.0, 0.0));
        cubic.curve_to((1.0, 0.0), (2.0, 0.1), (3.0, 0.3));
        let turn = turn_under(&cubic, 0.0, 1.0);
        assert!(turn > 1e-3, "shallow cubic turn {turn}");
        assert!(turn_under(&cubic.reverse_subpaths(), 0.0, 1.0) < -1e-3);

        let mut quad = BezPath::new();
        quad.move_to((0.0, 0.0));
        quad.quad_to((1.0, 0.0), (2.0, 0.1));
        assert!(turn_under(&quad, 0.0, 1.0) > 1e-3);
        let mut straight = BezPath::new();
        straight.move_to((0.0, 0.0));
        straight.curve_to((1.0, 1.0), (2.0, 2.0), (3.0, 3.0));
        assert_eq!(turn_under(&straight, 0.0, 1.0), 0.0);

        let el = cubic.elements()[1];
        assert_eq!(curve_steps(Point::ZERO, &el, 1), Some(1));
        let mut crowded = cubic;
        for i in 0..MAX_TURN_POINTS - 2 {
            crowded.line_to((4.0 + i as f64, 0.3));
        }
        assert!(turn_outline(&crowded, [0.0, 1.0]).points.len() <= MAX_TURN_POINTS);
    }

    #[test]
    fn partial_curve_brackets_measure_turn_between_samples() {
        let curve = CubicBez::new((0.0, 0.0), (20.0, 0.0), (40.0, 0.1), (60.0, 0.3));
        let mut path = BezPath::new();
        path.move_to(curve.p0);
        path.curve_to(curve.p1, curve.p2, curve.p3);
        assert_eq!(turn_outline(&path, [0.0, 1.0]).points.len(), 3);
        let length = arc_length(PathSeg::Cubic(curve));
        let fraction = |t| arc_length(PathSeg::Cubic(curve.subsegment(0.0..t))) / length;
        let (from, to) = (fraction(0.1), fraction(0.4));
        let expected = 0.004_f64.atan() - 0.001_f64.atan();
        assert!((turn_under(&path, 0.0, from) - 0.001_f64.atan()).abs() < 1e-5);
        assert!((turn_under(&path, to, 1.0) - (0.01_f64.atan() - 0.004_f64.atan())).abs() < 1e-5);
        let mut joined = BezPath::new();
        joined.move_to((0.0, -3.0));
        joined.line_to(curve.p0);
        joined.curve_to(curve.p1, curve.p2, curve.p3);
        joined.line_to((60.0, 3.3));
        let joined_fraction = |t| (3.0 + fraction(t) * length) / (6.0 + length);
        assert!((turn_under(&joined, joined_fraction(0.0), joined_fraction(0.1)) - 0.001_f64.atan()).abs() < 1e-5);
        assert!((turn_under(&joined, joined_fraction(0.4), joined_fraction(1.0)) - (0.01_f64.atan() - 0.004_f64.atan())).abs() < 1e-5);
        assert!((turn_under(&path, from, to) - expected).abs() < 1e-5);
        assert!((turn_under(&path.reverse_subpaths(), 1.0 - to, 1.0 - from) + expected).abs() < 1e-5);
        let mut closed = BezPath::new();
        closed.move_to(curve.p0);
        closed.line_to(curve.p3);
        closed.curve_to(curve.p2, curve.p1, curve.p0);
        closed.close_path();
        let closed_length = (curve.p3 - curve.p0).hypot() + length;
        assert!((turn_under(&closed, 1.0 - from * length / closed_length, 1.0) + 0.001_f64.atan()).abs() < 1e-5);
        let mut crowded = path;
        for i in 0..MAX_TURN_POINTS - 2 {
            crowded.line_to((61.0 + i as f64, 0.3));
        }
        let outline = turn_outline(&crowded, [0.0, 1.0]);
        assert_eq!(outline.points.len(), MAX_TURN_POINTS);
        assert_eq!(outline.points[1], curve.p3);
        let total = *outline.along.last().unwrap();
        assert!((turn_under(&crowded, from * length / total, to * length / total) - expected).abs() < 1e-5);
    }

    #[test]
    fn coarse_outline_retains_curves_containing_both_brackets() {
        let c = CubicBez::new((0.0, 0.0), (20.0, 0.0), (40.0, 0.1), (60.0, 0.3));
        let mut path = BezPath::new();
        path.move_to(c.p0);
        path.curve_to(c.p1, c.p2, c.p3);
        for i in 0..MAX_TURN_POINTS - 1 {
            let x = 60.0 + i as f64;
            path.curve_to((x + 0.3, 0.3), (x + 0.7, 0.3), (x + 1.0, 0.3));
        }
        let length = arc_length(PathSeg::Cubic(c)) + (MAX_TURN_POINTS - 1) as f64;
        let fraction = |t| arc_length(PathSeg::Cubic(c.subsegment(0.0..t))) / length;
        let expected = 0.004_f64.atan() - 0.001_f64.atan();
        assert!((turn_under(&path, fraction(0.1), fraction(0.4)) - expected).abs() < 1e-5);
    }

    #[test]
    fn near_closed_brackets_include_the_real_closing_edge() {
        let segments = [
            [0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 10.0, 0.0],
            [10.0, 0.0, 10.0, 0.0, 10.0, 10.0, 10.0, 10.0],
            [10.0, 10.0, 10.0, 10.0, 0.0008, 0.0, 0.0008, 0.0],
        ];
        let scale = Affine::scale(10.0);
        let end = length_fraction(&segments, 1.0, (0.0, 0.0), scale);
        let path = path_of(&segments, (0.0, 0.0), scale).to_bezpath();
        assert!(turn_under(&path, 0.0, end).abs() < 1e-9);
        let total: f64 = path.segments().map(arc_length).sum();
        assert!((end * total - 100.0).abs() < 1e-6);
    }

    #[test]
    fn a_long_open_path_does_not_acquire_a_wraparound_corner() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((100_000.0, 0.0));
        path.line_to((0.0, 100_000.0));
        path.line_to((100_000.0, 100_000.0));
        path.line_to((0.01, 0.01));
        // The real turns total -135 degrees; adding a fictitious seam cancels them.
        assert!((turn_under(&path, 0.0, 1.0) + 3.0 * std::f64::consts::FRAC_PI_4).abs() < 1e-9);
    }

    #[test]
    fn collapsed_handles_keep_the_one_sided_curve_tangent() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((0.0, 0.0), (0.0001, 0.0), (60.0, 30.0));
        let expected = 30.0_f64.atan2(60.0 - 0.0001);
        assert!((turn_under(&path, 0.0, 1.0) - expected).abs() < 1e-6);
        assert!((turn_under(&path.reverse_subpaths(), 0.0, 1.0) + expected).abs() < 1e-6);
    }

    #[test]
    fn empty_glyph_positions_do_not_disable_frame_spacing() {
        for positions in ["", "/21 << >>", "/21 << /1 [ ] /2 [ ] /3 [ ] /4 [ ] >>"] {
            let layout = read(format!("/0 << /99 /G {positions} >>").as_bytes()).unwrap();
            assert!(!has_glyph_positions(&layout, PathEffect::Rainbow), "{positions}");
        }
        let layout = read(b"/0 << /99 /G /21 << /1 [ 0 ] /2 [ 0 ] /3 [ 1 0 0 1 0 0 ] /4 [ 0 10 ] >> >>").unwrap();
        assert!(has_glyph_positions(&layout, PathEffect::Rainbow));
        assert_eq!(path_spacing(&layout, PathEffect::Rainbow), 0.0);
        let no_matrix = read(b"/0 << /99 /G /21 << /1 [ 0 ] /2 [ 0 ] /4 [ 0 10 ] >> >>").unwrap();
        assert!(!has_glyph_positions(&no_matrix, PathEffect::Rainbow));
        assert!(has_glyph_positions(&no_matrix, PathEffect::StairStep));
    }

    #[test]
    fn a_long_single_subpath_preserves_the_turn_of_a_small_later_curve() {
        let lead = 5e7;
        let curve = CubicBez::new((lead, 0.0), (lead + 0.1, 0.0), (lead + 0.2, 0.02), (lead + 0.3, 0.06));
        let mut path = BezPath::new();
        path.move_to(Point::ZERO);
        path.line_to(curve.p0);
        path.curve_to(curve.p1, curve.p2, curve.p3);
        let bracket = lead / (lead + arc_length(PathSeg::Cubic(curve)));
        assert!(turn_under(&path, bracket, 1.0) > 1e-3);
        let mut straight = BezPath::new();
        straight.move_to(Point::ZERO);
        straight.line_to(curve.p0);
        straight.curve_to((lead + 0.1, 0.0), (lead + 0.2, 0.0), (lead + 0.3, 0.0));
        assert_eq!(turn_under(&straight, 0.0, 1.0), 0.0);

        // Local rounding tolerances must keep representable corners under translation.
        let corner = |x: f64, size: f64| {
            let mut path = BezPath::new();
            path.move_to((x, 0.0));
            path.line_to((x + size, 0.0));
            path.line_to((x + size, size));
            turn_under(&path, 0.0, 1.0)
        };
        for size in [0.5, 0.005] {
            assert_eq!(corner(0.0, size), std::f64::consts::FRAC_PI_2);
            assert_eq!(corner(9e8, size), corner(0.0, size));
        }
    }

    #[test]
    fn short_curve_brackets_survive_a_very_long_lead_in() {
        let lead = 5e8;
        let curve = CubicBez::new((lead, 0.0), (lead + 0.1, 0.0), (lead + 0.2, 0.02), (lead + 0.3, 0.06));
        let curve_length = arc_length(PathSeg::Cubic(curve));
        let mut path = BezPath::new();
        path.move_to(Point::ZERO);
        path.line_to(curve.p0);
        path.curve_to(curve.p1, curve.p2, curve.p3);
        let length = lead + curve_length;
        let expected = (curve.p3 - curve.p2).atan2() - (curve.p1 - curve.p0).atan2();
        assert!((turn_under(&path, lead / length, 1.0) - expected).abs() < 1e-4);
        assert!((turn_under(&path.reverse_subpaths(), 0.0, curve_length / length) + expected).abs() < 1e-4);
        let fraction = |t| (lead + arc_length(PathSeg::Cubic(curve.subsegment(0.0..t)))) / length;
        let partial = curve.deriv().eval(0.8).to_vec2().atan2() - curve.deriv().eval(0.2).to_vec2().atan2();
        assert!((turn_under(&path, fraction(0.2), fraction(0.8)) - partial).abs() < 1e-3);
    }

    #[test]
    fn coarse_outline_keeps_short_brackets_after_a_very_long_lead_in() {
        let lead = 5e8;
        let curve = CubicBez::new((lead, 0.0), (lead + 0.1, 0.0), (lead + 0.2, 0.02), (lead + 0.3, 0.06));
        let curve_length = arc_length(PathSeg::Cubic(curve));
        let mut path = BezPath::new();
        path.move_to(Point::ZERO);
        path.line_to(curve.p0);
        path.curve_to(curve.p1, curve.p2, curve.p3);
        for i in 1..MAX_TURN_POINTS {
            path.line_to((curve.p3.x + i as f64, curve.p3.y));
        }
        let length = lead + curve_length + (MAX_TURN_POINTS - 1) as f64;
        let expected = (curve.p3 - curve.p2).atan2() - (curve.p1 - curve.p0).atan2();
        assert!((turn_under(&path, lead / length, (lead + curve_length) / length) - expected).abs() < 1e-4);
    }

    #[test]
    fn coarse_thinning_preserves_a_loop_strictly_inside_the_brackets() {
        let linear_cubic = |path: &mut BezPath, a: Point, b: Point| {
            path.curve_to(a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b);
        };
        let points = [Point::new(-100.0, 0.0), Point::ZERO, Point::new(30.0, 30.0), Point::new(-30.0, 30.0), Point::ZERO, Point::new(100.0, 0.0)];
        let mut path = BezPath::new();
        path.move_to(points[0]);
        for pair in points.windows(2) {
            linear_cubic(&mut path, pair[0], pair[1]);
        }
        let initial_length: f64 = path.segments().map(arc_length).sum();
        let full_turn = std::f64::consts::TAU;
        assert!((turn_under(&path, 50.0 / initial_length, (initial_length - 50.0) / initial_length) - full_turn).abs() < 1e-9);
        for i in 1..=(4 * MAX_TURN_POINTS - 5) {
            linear_cubic(&mut path, Point::new(99.0 + i as f64, 0.0), Point::new(100.0 + i as f64, 0.0));
        }
        let length: f64 = path.segments().map(arc_length).sum();
        let brackets = [50.0 / length, (initial_length - 50.0) / length];
        assert!(turn_outline(&path, brackets).points.len() <= MAX_TURN_POINTS);
        assert!((turn_under(&path, brackets[0], brackets[1]) - full_turn).abs() < 1e-9);
    }

    #[test]
    fn a_nearly_complete_lap_does_not_count_its_start_corner() {
        let mut path = BezPath::new();
        path.move_to(Point::ZERO);
        path.line_to((100.0, 100.0));
        path.line_to((0.0, 100.0));
        path.line_to((100.0, 0.0));
        path.close_path();
        let length: f64 = path.segments().map(arc_length).sum();
        assert!(turn_under(&path, 0.0, 1.0).abs() < 1e-9);
        assert!((turn_under(&path, 0.0, (length - 1e-4) / length) - 3.0 * std::f64::consts::FRAC_PI_4).abs() < 1e-9);
    }

    #[test]
    fn a_corner_inside_the_span_survives_a_very_long_lead_in() {
        for lead in [100.0, 5e8] {
            let mut path = BezPath::new();
            path.move_to(Point::ZERO);
            path.line_to((lead, 0.0));
            path.line_to((lead, 100.0));
            let length = lead + 100.0;
            let expected = std::f64::consts::FRAC_PI_2;
            assert!((turn_under(&path, (lead - 0.25) / length, 1.0) - expected).abs() < 1e-9);
            assert_eq!(turn_under(&path, lead / length, 1.0), 0.0);
        }
    }

    #[test]
    fn compound_path_brackets_measure_the_subpath_where_type_runs() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((10.0, 0.0));
        let mut curve = BezPath::new();
        curve.move_to((100.0, 100.0));
        curve.quad_to((110.0, 100.0), (110.0, 110.0));
        let line_length = craft_geom::ArcPath::new(&PathData::from_bezpath(&line)).len();
        let curve_length = craft_geom::ArcPath::new(&PathData::from_bezpath(&curve)).len();
        let seam = line_length / (line_length + curve_length);
        let curve_turn = turn_under(&curve, 0.0, 1.0);
        let mut compound = line.clone();
        compound.extend(curve.iter());
        assert!(curve_turn > 0.1);
        assert_eq!(turn_under(&compound, 0.0, seam), 0.0);
        let after = turn_under(&compound, seam, 1.0);
        assert!((after - curve_turn).abs() < 1e-6, "{after} against {curve_turn}");
        assert!((turn_under(&compound, 0.0, 1.0) - curve_turn).abs() < 0.2);

        // Parallel lines have no turn under type, even across distant subpaths. The same
        // remains true when their control polygon is thinned to fit the point budget.
        let mut parallel = line;
        parallel.move_to((100.0, 100.0));
        parallel.line_to((110.0, 100.0));
        assert_eq!(turn_under(&parallel, 0.0, 1.0), 0.0);
        for i in 0..MAX_TURN_POINTS {
            parallel.line_to((111.0 + i as f64, 100.0));
        }
        assert!(turn_outline(&parallel, [0.0, 1.0]).points.len() <= MAX_TURN_POINTS);
        assert_eq!(turn_under(&parallel, 0.0, 1.0), 0.0);

        // A far longer first subpath must not suppress the small real steps of the second.
        let mut long = BezPath::new();
        long.move_to((0.0, 0.0));
        long.line_to((5e8, 0.0));
        long.extend(curve.iter());
        let later = 5e8 / (5e8 + curve_length);
        assert!((turn_under(&long, later, 1.0) - curve_turn).abs() < 0.2);
    }

    /// A segment too far out for the text engine to measure measures nothing where the brackets
    /// are placed either: the bracket at the end of the 100 pt line before it is the path's end, as
    /// the text engine lays the type out. Measuring it instead would overflow and subdivide to the
    /// limit for each such segment. (The work itself can't be counted from outside the integrator;
    /// this pins that the measure that refuses it first is the one used.)
    #[test]
    fn a_segment_too_far_out_to_measure_has_no_length_for_the_brackets() {
        let segments = [[0.0, 0.0, 0.0, 0.0, 100.0, 0.0, 100.0, 0.0], [100.0, 0.0, 1e200, 1e200, -1e200, 1e200, 100.0, 100.0]];
        let measure = |t: f64| length_fraction(&segments, t, (0.0, 0.0), Affine::IDENTITY);
        assert_eq!(measure(1.0), 1.0);
        assert!((measure(0.5) - 0.5).abs() < 1e-9, "{}", measure(0.5));
    }

    /// Brackets on a segment too far out to measure, which has no length, lie at its start, even
    /// where the part of it before the bracket lies close enough in to measure: a bracket on it
    /// never lies past one at the end of it.
    #[test]
    fn a_bracket_on_a_segment_too_far_out_to_measure_lies_at_its_start() {
        let segments = [[0.0, 0.0, 2e9, 0.0, 2e9, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0, 100.0, 0.0, 100.0, 0.0]];
        let measure = |t: f64| length_fraction(&segments, t, (0.0, 0.0), Affine::IDENTITY);
        for t in [0.01, 0.5, 0.99] {
            assert!(measure(t) <= measure(1.0), "{t}: {} past {}", measure(t), measure(1.0));
        }
        assert!(measure(1.5) > measure(1.0));
    }

    /// A path whose outline would take more than [`MAX_TURN_POINTS`] points is measured on at most
    /// that many, and still turns as it bends, by about as much as the same shape drawn plainly,
    /// under the whole of it and under a stretch of it: a circle drawn in 200,000 straight steps
    /// (outlined by its corners, thinned), and a half circle drawn as one curve a billion points
    /// across (flattened more coarsely; its control points stay inside the coordinates the text
    /// engine measures). Flattened within a tenth of a point, the first takes 200,001 points and the
    /// second tens of thousands.
    #[test]
    fn a_path_too_detailed_to_flatten_turns_within_the_point_budget() {
        use std::f64::consts::{PI, TAU};
        let polygon = |steps: usize| {
            let mut p = BezPath::new();
            for i in 0..=steps {
                let a = TAU * i as f64 / steps as f64;
                let at = (50.0 * a.cos(), 50.0 * a.sin());
                if i == 0 { p.move_to(at) } else { p.line_to(at) }
            }
            p.close_path();
            p
        };
        let half_circle = |radius: f64| {
            let mut p = BezPath::new();
            p.move_to((-radius, 0.0));
            p.curve_to((-radius, -radius * 4.0 / 3.0), (radius, -radius * 4.0 / 3.0), (radius, 0.0));
            p
        };
        for (hostile, plain, from, to) in [
            (polygon(200_000), polygon(64), 0.0, 1.0),
            (polygon(200_000), polygon(64), 0.25, 0.5),
            (half_circle(5e8), half_circle(50.0), 0.0, 1.0),
            (half_circle(5e8), half_circle(50.0), 0.0, 0.25),
            (half_circle(5e8), half_circle(50.0), 0.25, 0.5),
        ] {
            let made = turn_outline(&hostile, [0.0, 1.0]).points.len();
            assert!(made <= MAX_TURN_POINTS, "{made} points");
            let (turn, expected) = (turn_under(&hostile, from, to), turn_under(&plain, from, to));
            assert!(expected.abs() > PI / 8.0, "{expected}");
            assert!(turn.signum() == expected.signum() && (turn - expected).abs() < PI / 8.0, "{from}..{to}: {turn} against {expected}");
        }
    }

    /// Key 11's codes for the effect and the alignment, each read on its own. The defaults are the
    /// keys left out.
    #[test]
    fn type_on_a_path_keeps_its_effect_and_alignment() {
        use PathAlign as A;
        use PathEffect as E;
        let read = |options: &str| {
            let (t, _) = on_path("type", on_path_frame_with(&circle(), [0.0, 3.99], options).unwrap());
            (t.path_effect, t.path_align)
        };
        assert_eq!(read(""), (E::Rainbow, A::Baseline));
        assert_eq!(read("/11 << /4 21 /18 21.0 /6 false /22 0.025 >>"), (E::Rainbow, A::Baseline));
        for (code, effect) in [(1, E::Skew), (2, E::Ribbon3d), (3, E::StairStep), (4, E::Gravity)] {
            assert_eq!(read(&format!("/11 << /1 {code} >>")), (effect, A::Baseline), "effect {code}");
        }
        for (code, align) in [(0, A::Ascender), (1, A::Descender), (2, A::Center)] {
            assert_eq!(read(&format!("/11 << /2 {code} >>")), (E::Rainbow, align), "alignment {code}");
        }
        assert_eq!(read("/11 << /1 3 /2 1 >>"), (E::StairStep, A::Descender));
    }

    /// A frame with key 6 true keeps the defaults, Flip included.
    #[test]
    fn type_on_a_path_with_key_6_true_keeps_the_defaults() {
        let Some(FrameKind::OnPath { options, .. }) = on_path_frame_with(&circle(), [0.0, 3.99], "/11 << /6 true /0 true /1 1 /2 0 >>") else {
            panic!("on a path")
        };
        assert_eq!(options, PathFrame::default());
    }

    /// Key 11 where it can't be read leaves the options at their defaults, each on its own.
    #[test]
    fn type_on_a_path_options_that_cannot_be_read_keep_their_defaults() {
        let bad = ["5", "-1", "1.5", "1e300", "(1)", "true", "/Skew", "[ 1 ]", "<< /0 1 >>"];
        for value in bad {
            for key in ["1", "2", "0"] {
                let Some(FrameKind::OnPath { options, .. }) = on_path_frame_with(&circle(), [0.0, 3.99], &format!("/11 << /{key} {value} >>")) else {
                    panic!("on a path")
                };
                let expected = PathFrame { flip: key == "0" && value == "true", ..PathFrame::default() };
                assert_eq!(options, expected, "key {key} value {value}");
            }
        }
        for whole in ["3", "true", "(x)", "[ /1 1 ]"] {
            let Some(FrameKind::OnPath { options, .. }) = on_path_frame_with(&circle(), [0.0, 3.99], &format!("/11 {whole}")) else {
                panic!("on a path")
            };
            assert_eq!(options, PathFrame::default(), "{whole}");
        }
        // One option that can't be read leaves the other as the frame keeps it.
        let Some(FrameKind::OnPath { options, .. }) = on_path_frame_with(&circle(), [0.0, 3.99], "/11 << /1 9 /2 2 >>") else { panic!("on a path") };
        assert_eq!((options.effect, options.align), (PathEffect::Rainbow, PathAlign::Center));
    }

    /// The first point of type on a path's path, and its span.
    fn flipped_on_path(frames: Vec<FrameKind>, frame: usize) -> (f64, (f64, f64)) {
        let mut st = story("type", &[0.0], &Para::default());
        st.frames = frames;
        let mut node = st.node(NodeId(1), frame, (0.0, 0.0), Affine::IDENTITY).unwrap();
        st.flip_on_path(&mut node, frame);
        let NodeKind::Text(t) = node.kind else { panic!("not type") };
        let vectorcraft_doc::TextKind::OnPath { path, .. } = &t.kind else { panic!("type on a path") };
        let Some(kurbo::PathEl::MoveTo(first)) = path.to_bezpath().elements().first().copied() else { panic!("a path") };
        (first.x + CANVAS_CENTRE, t.kind.path_span().unwrap())
    }

    /// Flip is a flag: the frame's path and range run as before the flip, so the type flips once,
    /// keeps its stretch of the path, and the path runs from its far end.
    #[test]
    fn flipped_type_on_a_path_runs_the_path_the_other_way_once() {
        let open = [[0.0, 0.0, 30.0, 0.0, 70.0, 0.0, 100.0, 0.0], [100.0, 0.0, 130.0, 0.0, 170.0, 0.0, 200.0, 0.0]];
        let frame = |options: &str| vec![on_path_frame_with(&open, [0.5, 1.5], options).unwrap()];
        let (first, (from, to)) = flipped_on_path(frame("/11 << /0 false >>"), 0);
        assert_eq!(first, 0.0);
        assert!((from - 0.25).abs() < 1e-3 && (to - 0.75).abs() < 1e-3, "{from} {to}");
        let (first, (from, to)) = flipped_on_path(frame("/11 << /0 true >>"), 0);
        assert_eq!(first, 200.0, "from the path's far end");
        assert!((from - 0.25).abs() < 1e-3 && (to - 0.75).abs() < 1e-3, "the same stretch: {from} {to}");
    }

    /// The end of an open path's range, which doesn't move unflipped type, is where flipped type
    /// starts: a range that ends just short of the path's end starts the type that far from it.
    #[test]
    fn flipped_type_on_an_open_path_starts_at_the_end_of_its_range() {
        let third = 100.0 / 3.0;
        let line = [[0.0, 0.0, third, 0.0, 2.0 * third, 0.0, 100.0, 0.0]];
        let frame = |options: &str| vec![on_path_frame_with(&line, [0.0, 0.99], options).unwrap()];
        let (_, (from, to)) = flipped_on_path(frame("/11 << /0 true >>"), 0);
        assert!((from - 0.01).abs() < 1e-3 && (to - 1.0).abs() < 1e-3, "{from} {to}");
        let (_, (from, to)) = flipped_on_path(frame(""), 0);
        assert!(from.abs() < 1e-3 && (to - 1.0).abs() < 1e-3, "unflipped: {from} {to}");
    }

    /// Round a closed path, a flip keeps the stretch too, and each frame of a thread keeps its own
    /// options.
    #[test]
    fn each_frame_of_type_on_a_path_keeps_its_options() {
        let mut st = story("type", &[0.0], &Para::default());
        st.frames = vec![
            on_path_frame_with(&circle(), [0.5, 2.5], "/11 << /0 true /1 1 >>").unwrap(),
            on_path_frame_with(&circle(), [0.0, 3.99], "/11 << /2 0 >>").unwrap(),
        ];
        let mut first = st.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
        let mut second = st.node(NodeId(2), 1, (0.0, 0.0), Affine::IDENTITY).unwrap();
        let before = first.clone();
        st.flip_on_path(&mut first, 0);
        assert_ne!(before, first, "the first frame flips");
        let before = second.clone();
        st.flip_on_path(&mut second, 1);
        assert_eq!(before, second, "the second frame doesn't");
        let (NodeKind::Text(a), NodeKind::Text(b)) = (&first.kind, &second.kind) else { panic!("not type") };
        assert_eq!((a.path_effect, a.path_align), (PathEffect::Skew, PathAlign::Baseline));
        assert_eq!((b.path_effect, b.path_align), (PathEffect::Rainbow, PathAlign::Ascender));
        let (from, to) = a.kind.path_span().unwrap();
        assert!((to - from - 0.5).abs() < 1e-3, "{from} {to}");
    }

    /// Round a closed path the file writes the end bracket unwrapped, past the last segment (the
    /// start plus the run): the type keeps that run, nearly the whole circle here, not the bit
    /// from the start to the path's end.
    #[test]
    fn type_on_a_closed_path_keeps_its_unwrapped_end() {
        let Some(FrameKind::OnPath { start, end, .. }) = on_path_frame(&circle(), [3.86426, 7.85426]) else { panic!("on a path") };
        assert!((start - 3.86426).abs() < 1e-9 && (end - 3.85426).abs() < 1e-9, "{start} {end}");
        let (t, span) = on_path("type", on_path_frame(&circle(), [3.86426, 7.85426]).unwrap());
        assert!((span - 0.9975).abs() < 1e-3, "{span}");
        assert_eq!(t.plain_text(), "type");
        // Wrapped the other way, or below zero, the brackets are the same places.
        for range in [[3.86426, 3.85426], [-0.13574, 3.85426]] {
            let (_, other) = on_path("type", on_path_frame(&circle(), range).unwrap());
            assert!((other - span).abs() < 1e-6, "{range:?}: {other}");
        }
        // Values that aren't numbers fall back to the start of the path, a full turn.
        let Some(FrameKind::OnPath { start, end, .. }) = on_path_frame(&circle(), [f64::NAN, f64::INFINITY]) else { panic!("on a path") };
        assert!(start.is_finite() && end.is_finite());
    }

    /// A range inside the loop is kept as it is, and a run of exactly the loop is a full turn,
    /// where a short line of type doesn't overflow.
    #[test]
    fn type_on_a_closed_path_keeps_a_range_inside_it_and_a_full_turn() {
        let (_, half) = on_path("type", on_path_frame(&circle(), [0.5, 2.5]).unwrap());
        assert!((half - 0.5).abs() < 1e-3, "{half}");
        let (t, full) = on_path("type", on_path_frame(&circle(), [1.0, 5.0]).unwrap());
        assert!((full - 1.0).abs() < 1e-9, "{full}");
        assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "a short line fits a full turn");
    }

    /// An open path keeps clamping: a range past its end stops at it.
    #[test]
    fn type_on_an_open_path_clamps_its_range() {
        let open: Vec<[f64; 8]> = circle().into_iter().take(2).collect();
        let Some(FrameKind::OnPath { start, end, .. }) = on_path_frame(&open, [0.5, 7.0]) else { panic!("on a path") };
        assert_eq!((start, end), (0.5, 2.0));
        let (_, span) = on_path("type", on_path_frame(&open, [0.5, 7.0]).unwrap());
        assert!((span - 0.75).abs() < 1e-3, "{span}");
    }

    /// A frame's matrix and its segments are each checked for their length before any of their numbers
    /// is read: a matrix of more than 6 numbers, and segments that aren't whole or are more than
    /// [`MAX_SEGMENTS`], leave the frame out and cost no more numbers read than an empty list. Of a
    /// range only the start and end are read.
    #[test]
    fn a_frames_long_lists_are_not_read_through() {
        let frame = |doc: String| {
            let texts = Texts {
                stories: vec![],
                fonts: vec![],
                defaults: Val::Dict(BTreeMap::new()),
                para_defaults: Val::Dict(BTreeMap::new()),
                char_sheets: vec![],
                char_style_names: vec![],
                para_sheets: vec![],
                para_style_names: vec![],
                frames: vec![read(doc.as_bytes()).unwrap()],
                paints: HashMap::new(),
                default_black: Color::BLACK,
                kinsoku_sets: vec![],
                mojikumi_sets: vec![],
                scripts: Scripts::default(),
            };
            numbers_read(|| texts.frame(0))
        };
        let nums = |v: &[f64]| v.iter().map(|n| format!("{n}")).collect::<Vec<_>>().join(" ");
        let long = |n: usize| vec!["0.5"; n].join(" ");
        let area = |segments: &str, options: &str| frame(format!("/0 << /1 << /0 [ {segments} ] >> /2 << /0 1 {options} >> >>"));
        let rectangle = nums(&area_segments().concat());
        // The matrix.
        let (scaled, _) = area(&rectangle, "/2 [ 2 0 0 2 0 0 ]");
        let Some(FrameKind::Area(_, _, matrix)) = scaled else { panic!("area type: {scaled:?}") };
        assert_eq!(matrix, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        let (empty, read_empty) = area(&rectangle, "/2 [ ]");
        assert_eq!(empty, None);
        let (short, read_short) = area(&rectangle, "/2 [ 2 0 0 2 0 ]");
        assert_eq!(short, None);
        assert_eq!(read_short, read_empty, "numbers read of a short matrix");
        let (refused, read_long) = area(&rectangle, &format!("/2 [ {} ]", long(100_000)));
        assert_eq!(refused, None);
        assert_eq!(read_long, read_empty, "numbers read of a long matrix");
        // The segments.
        assert!(area(&rectangle, "").0.is_some());
        let (none, read_none) = area("", "");
        assert_eq!(none, None);
        let (part, read_part) = area("10 20 10 20 210 20 210", "");
        assert_eq!(part, None);
        assert_eq!(read_part, read_none, "numbers read of part of a segment");
        let (at_limit, _) = area(&long(8 * MAX_SEGMENTS), "");
        let Some(FrameKind::Area(segments, _, _)) = at_limit else { panic!("area type: {at_limit:?}") };
        assert_eq!(segments.len(), MAX_SEGMENTS);
        let (refused, read_long) = area(&long(8 * (MAX_SEGMENTS + 1)), "");
        assert_eq!(refused, None);
        assert_eq!(read_long, read_none, "numbers read of too many segments");
        // The range.
        let open: Vec<[f64; 8]> = circle().into_iter().take(2).collect();
        let on_path = |range: &str| frame(format!("/0 << /1 << /0 [ {} ] >> /2 << /0 2 /6 [ {range} ] >> >>", nums(&open.concat())));
        let (ranged, read_two) = on_path("0.5 1.5");
        let Some(FrameKind::OnPath { start, end, .. }) = ranged else { panic!("on a path: {ranged:?}") };
        assert_eq!((start, end), (0.5, 1.5));
        let (ranged, read_long) = on_path(&format!("0.5 1.5 {}", long(100_000)));
        let Some(FrameKind::OnPath { start, end, .. }) = ranged else { panic!("on a path: {ranged:?}") };
        assert_eq!((start, end), (0.5, 1.5));
        assert!(read_long <= read_two, "{read_long} numbers read, {read_two} with a start and an end");
        // What follows the end needn't be a number; a start that isn't one leaves the range out.
        for (range, want) in [("0.5 1.5 /nil", (0.5, 1.5)), ("/nil 1.5", (0.0, 2.0))] {
            let Some(FrameKind::OnPath { start, end, .. }) = on_path(range).0 else { panic!("on a path: {range}") };
            assert_eq!((start, end), want, "{range}");
        }
    }

    /// A point-type story of `text` whose lines start at the heights `ys` (the layout's own: where
    /// the paragraph spacing has put them), every paragraph styled `para`.
    pub(super) fn story(text: &str, ys: &[f64], para: &Para) -> Story {
        let size = 13.0;
        let paras = text.split_inclusive('\r').map(|p| (p.chars().count(), para.clone())).collect();
        Story {
            text: text.to_string(),
            anchor: (0.0, 0.0),
            lines: ys.iter().map(|y| (0.0, *y)).collect(),
            laid_out: vec![],
            spacing: None,
            frames: vec![FrameKind::Point([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])],
            paras,
            runs: vec![(
                text.chars().count(),
                Style {
                    style_name: None,
                    font: None,
                    font_name_cut: false,
                    size,
                    leading: None,
                    tracking: 0.0,
                    baseline_shift: 0.0,
                    rotation: 0.0,
                    auto_kerning: AutoKerning::Metrics,
                    h_scale: 1.0,
                    v_scale: 1.0,
                    fill: Some(Color::BLACK),
                    overprint_fill: false,
                    stroke: None,
                    fill_paint: None,
                    stroke_paint: None,
                    stroke_width: 0.0,
                    stroke_cap: LineCap::Butt,
                    stroke_join: LineJoin::Miter,
                    stroke_miter_limit: 10.0,
                    overprint_stroke: false,
                    caps: 0,
                    small_caps_size: DocSetup::default().small_caps_size,
                    position: CharPosition::Normal,
                    tate_chu_yoko: false,
                    standard_vertical_roman: false,
                    language: None,
                    aki_left: 0.0,
                    aki_right: 0.0,
                    underline: false,
                    strikethrough: false,
                    open_type: OpenType::default(),
                },
            )],
            kerns: vec![],
            path_spacing: None,
            vertical: false,
            tabs_left_out: false.into(),
        }
    }

    /// A stroke whose weight reaches the document's limit at the frame's scale and the art's fits, a
    /// heavier one doesn't, and the weight of type without a stroke doesn't count.
    #[test]
    fn a_stroke_fits_up_to_the_weight_limit() {
        let mut s = story("Type\r", &[0.0], &Para::default());
        let matrix = [50.0, 0.0, 0.0, 50.0, 0.0, 0.0];
        s.frames = vec![FrameKind::Point(matrix)];
        let at = Affine::scale(10.0);
        for (stroke, width, fits) in [(Some(Color::BLACK), 8000.0, true), (Some(Color::BLACK), 8001.0, false), (None, 8001.0, true)] {
            (s.runs[0].1.stroke, s.runs[0].1.stroke_width) = (stroke, width);
            assert_eq!(s.clamped_lengths_fit(0, at), fits, "{stroke:?} {width}");
        }
        (s.runs[0].1.stroke, s.runs[0].1.stroke_width) = (Some(Color::BLACK), 8000.0);
        let node = s.node(NodeId(1), 0, (0.0, 0.0), at).unwrap();
        let NodeKind::Text(t) = &node.kind else { panic!("{node:?}") };
        assert_eq!(t.runs[0].style.stroke_width, vectorcraft_doc::MAX_COORD);

        let mut heavy = s.runs[0].1.clone();
        heavy.stroke_width = 8001.0;
        s.runs[0].0 = 4;
        s.runs.push((1, heavy.clone()));
        assert!(s.clamped_lengths_fit(0, at), "stroke on the final return");
        s.runs[0].0 = 3;
        s.runs[1].0 = 2;
        assert!(!s.clamped_lengths_fit(0, at), "stroke on a kept character");

        let mut blank = story("\r", &[0.0], &Para::default());
        blank.runs[0].1 = heavy;
        blank.frames[0] = FrameKind::Point(matrix);
        assert!(blank.clamped_lengths_fit(0, at), "blank point story");
        blank.frames[0] = FrameKind::Area(vec![], AreaFrame::default(), matrix);
        assert!(!blank.clamped_lengths_fit(0, at), "blank area frame");
    }

    /// An area's gutters and first baseline minimum fit up to 10,000 points at the art's scale.
    #[test]
    fn area_lengths_fit_up_to_their_limit() {
        type Set = fn(&mut AreaFrame, f64);
        let sets: [(&str, Set); 3] = [
            ("row gutter", |o, v| o.row_gutter = Some(v)),
            ("column gutter", |o, v| o.column_gutter = Some(v)),
            ("first baseline", |o, v| o.first_baseline = Some((vectorcraft_doc::FirstBaseline::Fixed, v))),
        ];
        let mut s = story("Type\r", &[0.0], &Para::default());
        for (what, set) in sets {
            for (length, fits) in [(1000.0, true), (1001.0, false)] {
                let mut options = AreaFrame::default();
                set(&mut options, length);
                s.frames = vec![FrameKind::Area(vec![], options, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])];
                assert_eq!(s.clamped_lengths_fit(0, Affine::scale(10.0)), fits, "{what} {length}");
            }
        }
    }

    /// A layout of glyphs `advances` wide round a circle of radius `radius` (y down), from its left,
    /// outside it (their feet towards its centre) or inside it, the length of the circle between
    /// their centres `fraction` of their advances' mean.
    fn round_layout(advances: &[f64], radius: f64, outside: bool, fraction: f64) -> Val {
        round_layout_with(advances, radius, outside, fraction, "", false)
    }

    /// The same with `extra` in the line's `G`, and baselines that stay level as 3D Ribbon's do when
    /// `level`.
    fn round_layout_with(advances: &[f64], radius: f64, outside: bool, fraction: f64, extra: &str, level: bool) -> Val {
        let sign = if outside { 1.0 } else { -1.0 };
        let (mut xs, mut ys, mut matrices, mut ends) = (vec![], vec![], vec![], vec![0.0]);
        let mut angle = std::f64::consts::PI;
        for (i, a) in advances.iter().enumerate() {
            if i > 0 {
                angle += sign * (advances[i - 1] + a) * 0.5 * fraction / radius;
            }
            // Outside, clockwise on the page (y down); inside, the other way round.
            let along = (-angle.sin() * sign, angle.cos() * sign);
            let centre = (radius * angle.cos(), radius * angle.sin());
            let baseline = if level { (1.0, 0.0) } else { along };
            xs.push(centre.0 - baseline.0 * a * 0.5);
            ys.push(centre.1 - baseline.1 * a * 0.5);
            matrices.extend([baseline.0, baseline.1, -along.1, along.0, 0.0, 0.0]);
            ends.push(ends[i] + a);
        }
        let nums = |v: &[f64]| v.iter().map(|n| format!("{n}")).collect::<Vec<_>>().join(" ");
        let doc = format!(
            "/0 << /99 /F /6 [ << /99 /L /6 [ << /99 /S /6 [ << /99 /G {extra} /21 << /1 [ {} ] /2 [ {} ] /3 [ {} ] /4 [ {} ] >> >> ] >> ] >> ] >>",
            nums(&xs),
            nums(&ys),
            nums(&matrices),
            nums(&ends)
        );
        read(doc.as_bytes()).unwrap().get("0").unwrap().clone()
    }

    /// The file lays type on a path out closer round the outside of a curve and further apart round
    /// the inside: the spacing that does that is read from its layout, as the text engine's model
    /// has it (length + turn × spacing = advance).
    #[test]
    fn the_layout_of_type_on_a_path_gives_its_spacing() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        // Outside a circle of radius 100, 10 above the path: the centres are 100/110 of the advances apart.
        let rainbow = PathEffect::Rainbow;
        let spacing = path_spacing(&round_layout(&advances, 100.0, true, 100.0 / 110.0), rainbow);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
        // Inside it, 20 above the path: 100/80 of them.
        let spacing = path_spacing(&round_layout(&advances, 100.0, false, 100.0 / 80.0), rainbow);
        assert!((spacing - 20.0).abs() < 1e-6, "{spacing}");
        // At their advances: none.
        assert!(path_spacing(&round_layout(&advances, 100.0, true, 1.0), rainbow).abs() < 1e-6);
        // Corners (here a turn of about four radians from glyph to glyph) aren't taken for a curve.
        assert_eq!(path_spacing(&round_layout(&advances, 5.0, true, 1.0), rainbow), 0.0);
        // A straight line turns nowhere, and a layout without glyphs says nothing.
        assert_eq!(path_spacing(&round_layout(&advances, 1e12, true, 0.9), rainbow), 0.0);
        assert_eq!(path_spacing(&read(b"/99 /F").unwrap(), rainbow), 0.0);
    }

    /// Align to Path moves the baselines off the path, and the spacing is the one on the path. On a
    /// circle of radius 100 with spacing 10, the path's length between two centres is 100/110 of
    /// their advances. Baselines on a smaller or larger circle are that much closer or further.
    #[test]
    fn the_spacing_of_aligned_type_is_measured_on_its_path() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        let fit =
            |radius: f64, extra: &str| path_spacing(&round_layout_with(&advances, radius, true, radius / 110.0, extra, false), PathEffect::Rainbow);
        // 20 towards the feet: Ascender.
        let spacing = fit(80.0, "/0 << /0 [ 0 20 ] >>");
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
        // 8 away from them: Descender.
        let spacing = fit(108.0, "/0 << /0 [ 0 -8 ] >>");
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
        // A distance that can't be read counts as none.
        for bad in ["/0 3", "/0 << /0 (x) >>", "/0 << /0 [ 0 ] >>"] {
            let spacing = fit(100.0, bad);
            assert!((spacing - 10.0).abs() < 1e-6, "{bad}: {spacing}");
        }
        // Skew's feet are upright: its alignment moves the baselines without changing their
        // lengths, so the distance doesn't count.
        let layout = |extra: &str| round_layout_with(&advances, 100.0, true, 100.0 / 110.0, extra, false);
        let plain = path_spacing(&layout(""), PathEffect::Skew);
        let aligned = path_spacing(&layout("/0 << /0 [ 0 20 ] >>"), PathEffect::Skew);
        assert!((aligned - plain).abs() < 1e-9, "{plain} {aligned}");
        // 3D Ribbon's feet are square to the path, as Rainbow's are.
        let level = round_layout_with(&advances, 80.0, true, 80.0 / 110.0, "/0 << /0 [ 0 20 ] >>", true);
        let spacing = path_spacing(&level, PathEffect::Ribbon3d);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
    }

    /// The points a story's layout keeps (its frame's point, the layout's anchor, a line's offset and
    /// its segment's, and a glyph run's distance from its path) cost no more numbers read when their
    /// lists go on past the point. The frame's point is left out then. For each of the others, at
    /// most the first two items are read.
    #[test]
    fn layout_points_are_not_read_past_the_point() {
        let long = |point: &str| format!("{point} {}", vec!["0.5"; 100_000].join(" "));
        let story = |point: &str, anchor: &str, line: &str, segment: &str| {
            let layout = format!(
                "<< /99 /F /0 << /0 [ {anchor} ] >> /6 [ << /99 /L /0 << /0 [ {line} ] >> /6 [ << /99 /S /0 << /0 [ {segment} ] >> >> ] >> ] >>"
            );
            let texts = Texts {
                stories: vec![read(format!("/0 << /0 (type\r) >> /1 << /0 [ << /0 0 >> ] /2 {layout} >>").as_bytes()).unwrap()],
                fonts: vec![],
                defaults: Val::Dict(BTreeMap::new()),
                para_defaults: Val::Dict(BTreeMap::new()),
                char_sheets: vec![],
                char_style_names: vec![],
                para_sheets: vec![],
                para_style_names: vec![],
                frames: vec![read(format!("/0 << /0 [ {point} ] /2 << /0 0 >> >>").as_bytes()).unwrap()],
                paints: HashMap::new(),
                default_black: Color::BLACK,
                kinsoku_sets: vec![],
                mojikumi_sets: vec![],
                scripts: Scripts::default(),
            };
            let (s, count) = numbers_read(|| texts.story(0).unwrap());
            ((s.anchor, s.lines), count)
        };
        // Without a layout anchor, point type's anchor is its frame's point.
        assert_eq!(story("10 20", "", "5 6", "7 8").0.0, (10.0, 20.0));
        let (without, read_none) = story("", "", "5 6", "7 8");
        assert_eq!(without.0, (0.0, 0.0));
        assert_eq!(story(&long("10 20"), "", "5 6", "7 8"), (without, read_none), "the frame's point");
        let (plain, read_right) = story("10 20", "30 40", "5 6", "7 8");
        assert_eq!(plain, ((30.0, 40.0), vec![(12.0, 6.0)]));
        assert_eq!(story("10 20", "30 40", "5 6", "7").0, plain, "its segment's offset needs one number");
        for ((got, read_long), what) in [
            (story("10 20", &long("30 40"), "5 6", "7 8"), "the layout's anchor"),
            (story("10 20", "30 40", &long("5 6"), "7 8"), "a line's offset"),
            (story("10 20", "30 40", "5 6", &long("7 8")), "its segment's offset"),
        ] {
            assert_eq!(got, plain, "{what}");
            assert!(read_long <= read_right, "{what}: {read_long} numbers read, {read_right} with points");
        }
        for (got, what) in [
            (story("10 20", "30 40 /nil", "5 6", "7 8").0, "the layout's anchor"),
            (story("10 20", "30 40", "5 6 /nil", "7 8").0, "a line's offset"),
            (story("10 20", "30 40", "5 6", "7 /nil").0, "its segment's offset"),
        ] {
            assert_eq!(got, plain, "{what}");
        }
        // A glyph run's distance from the path, on a circle of radius 100.
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        let spacing = |extra: &str| {
            let layout = round_layout_with(&advances, 100.0, true, 100.0 / 110.0, extra, false);
            numbers_read(|| path_spacing(&layout, PathEffect::Rainbow))
        };
        let (aligned, read_right) = spacing("/0 << /0 [ 3 20 ] >>");
        assert!((aligned - spacing("").0).abs() > 1e-3, "the distance counts: {aligned}");
        let (from_long, read_long) = spacing(&format!("/0 << /0 [ {} ] >>", long("3 20")));
        assert_eq!(from_long, aligned);
        assert!(read_long <= read_right, "a glyph run's distance: {read_long} numbers read, {read_right} with a point");
        assert_eq!(spacing("/0 << /0 [ 3 20 /nil ] >>").0, aligned);
    }

    /// A line with a segment whose offset, or whose segment's offset, can't be read still takes its
    /// place among the lines, so the next line's characters stay where the file has them.
    #[test]
    fn a_line_without_a_readable_offset_keeps_its_place() {
        // Three lines, the middle one with the offsets `line` and `segment`: each line's text and
        // where it starts in the layout.
        let starts = |line: &str, segment: &str| {
            let node = |line: &str, segment: &str| format!("<< /99 /L /0 << /0 {line} >> /6 [ << /99 /S /0 << /0 {segment} >> >> ] >>");
            let layout = format!(
                "<< /99 /F /0 << /0 [ 0 0 ] >> /6 [ {} {} {} ] >>",
                node("[ 1 10 ]", "[ 0 ]"),
                node(line, segment),
                node("[ 3 30 ]", "[ 0 ]")
            );
            let texts = Texts {
                stories: vec![read(format!("/0 << /0 (a\rb\rc\r) >> /1 << /0 [ << /0 0 >> ] /2 {layout} >>").as_bytes()).unwrap()],
                frames: vec![read(b"/0 << /2 << /0 0 >> >>").unwrap()],
                ..patterned_texts()
            };
            let lines = texts.story(0).unwrap().line_starts((CANVAS_CENTRE, -CANVAS_CENTRE));
            lines.into_iter().map(|(text, (x, y))| (text, x, -y)).collect::<Vec<_>>()
        };
        let expected = |x: f64, y: f64| vec![("a".to_string(), 1.0, 10.0), ("b".to_string(), x, y), ("c".to_string(), 3.0, 30.0)];
        assert_eq!(starts("[ 2 20 ]", "[ 5 ]"), expected(7.0, 20.0));
        for unread in ["[ ]", "[ 2 ]", "[ 2 /nil ]", "[ /nil 20 ]", "2"] {
            assert_eq!(starts(unread, "[ 5 ]"), expected(5.0, 0.0), "the line's offset is {unread}");
        }
        for unread in ["[ ]", "[ /nil ]", "5"] {
            assert_eq!(starts("[ 2 20 ]", unread), expected(2.0, 20.0), "its segment's offset is {unread}");
        }
    }

    /// Skew's feet stay upright, so on a straight path at 30 degrees they are not square to it. The
    /// path turns nowhere, so glyphs set further apart than their advances give no spacing, going
    /// right or left.
    #[test]
    fn skewed_type_on_a_straight_tilted_path_has_no_spacing() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        for degrees in [30.0f64, 210.0] {
            let along = kurbo::Vec2::new(degrees.to_radians().cos(), degrees.to_radians().sin());
            let (mut at, mut glyphs) = (0.0, vec![]);
            for (i, a) in advances.iter().enumerate() {
                if i > 0 {
                    at += (advances[i - 1] + a) * 0.5 * 1.2;
                }
                glyphs.push((Point::ORIGIN + along * at, along));
            }
            let layout = upright_layout(&advances, &glyphs);
            for effect in [PathEffect::Skew, PathEffect::StairStep, PathEffect::Gravity] {
                let spacing = path_spacing(&layout, effect);
                assert!(spacing.abs() < 1e-9, "{degrees}, {effect:?}: {spacing}");
            }
        }
    }

    /// Round the bottom of a circle the path runs left, and Skew's upright feet point away from the
    /// side the path turns to: the turn is still measured as Rainbow's is. Outside a circle of
    /// radius 100, 10 above the path, the centres are 100/110 of the advances apart: spacing 10.
    #[test]
    fn skewed_type_running_left_round_a_curve_gives_its_spacing() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        let mut angle = std::f64::consts::FRAC_PI_2 - 0.2;
        let mut glyphs = vec![];
        for (i, a) in advances.iter().enumerate() {
            if i > 0 {
                angle += (advances[i - 1] + a) * 0.5 * (100.0 / 110.0) / 100.0;
            }
            glyphs.push((Point::new(100.0 * angle.cos(), 100.0 * angle.sin()), kurbo::Vec2::new(-angle.sin(), angle.cos())));
        }
        let spacing = path_spacing(&upright_layout(&advances, &glyphs), PathEffect::Skew);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
    }

    /// A line's layout whose glyphs have their centres and baselines `glyphs` and upright feet, as
    /// Skew's are.
    fn upright_layout(advances: &[f64], glyphs: &[(Point, kurbo::Vec2)]) -> Val {
        let glyphs: Vec<(Point, [f64; 4])> = glyphs.iter().map(|(centre, along)| (*centre, [along.x, along.y, 0.0, 1.0])).collect();
        line_layout(advances, &glyphs, "")
    }

    /// A line's layout, `extra` in its `G`, whose glyphs have their centres and matrices `glyphs`.
    fn line_layout(advances: &[f64], glyphs: &[(Point, [f64; 4])], extra: &str) -> Val {
        let (mut xs, mut ys, mut matrices, mut ends) = (vec![], vec![], vec![], vec![0.0]);
        for (i, (a, (centre, [m0, m1, m2, m3]))) in advances.iter().zip(glyphs).enumerate() {
            xs.push(centre.x - m0 * a * 0.5);
            ys.push(centre.y - m1 * a * 0.5);
            matrices.extend([*m0, *m1, *m2, *m3, 0.0, 0.0]);
            ends.push(ends[i] + a);
        }
        let nums = |v: &[f64]| v.iter().map(|n| format!("{n}")).collect::<Vec<_>>().join(" ");
        let doc = format!(
            "/0 << /99 /F /6 [ << /99 /L /6 [ << /99 /S /6 [ << /99 /G {extra} /21 << /1 [ {} ] /2 [ {} ] /3 [ {} ] /4 [ {} ] >> >> ] >> ] >> ] >>",
            nums(&xs),
            nums(&ys),
            nums(&matrices),
            nums(&ends)
        );
        read(doc.as_bytes()).unwrap().get("0").unwrap().clone()
    }

    /// 3D Ribbon keeps its baselines level, so its glyphs' feet show how the path turns.
    #[test]
    fn the_spacing_of_3d_ribbon_type_follows_the_feet_of_its_glyphs() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        let layout = round_layout_with(&advances, 100.0, true, 100.0 / 110.0, "", true);
        let spacing = path_spacing(&layout, PathEffect::Ribbon3d);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
    }

    /// Where the path runs left, 3D Ribbon's level baseline faces left and its foot turns round with
    /// it. Round a circle of radius 100 through the place where the path runs straight up, the glyphs
    /// on either side of it are still read as following one curve: spacing 10.
    #[test]
    fn the_spacing_of_3d_ribbon_type_holds_where_the_path_turns_back() {
        let advances = [20.0, 30.0];
        let mut angle = std::f64::consts::PI - 0.1;
        let mut glyphs = vec![];
        for (i, a) in advances.iter().enumerate() {
            if i > 0 {
                angle += (advances[i - 1] + a) * 0.5 * (100.0 / 110.0) / 100.0;
            }
            let along = kurbo::Vec2::new(-angle.sin(), angle.cos());
            let side = if along.x < 0.0 { -1.0 } else { 1.0 };
            glyphs.push((Point::new(100.0 * angle.cos(), 100.0 * angle.sin()), [side, 0.0, -along.y * side, along.x * side]));
        }
        assert!(glyphs.first().is_some_and(|(_, m)| m[0] < 0.0) && glyphs.last().is_some_and(|(_, m)| m[0] > 0.0));
        let spacing = path_spacing(&line_layout(&advances, &glyphs, ""), PathEffect::Ribbon3d);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
    }

    /// Stair Step's glyphs stay upright, each origin on the path, its step the path's length to the
    /// next. On a circle of radius 100 with spacing 10, each step is 100/110 of the glyph's advance;
    /// moved 20 down by an alignment, the origins give the same spacing.
    #[test]
    fn the_spacing_of_stair_step_type_follows_the_origins_of_its_glyphs() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        for rise in [0.0, 20.0] {
            let mut s = 0.0;
            let mut glyphs = vec![];
            for a in advances {
                let angle = std::f64::consts::PI + s / 100.0;
                // `line_layout` takes centres: half an advance along the level baseline.
                glyphs.push((Point::new(100.0 * angle.cos() + a * 0.5, 100.0 * angle.sin() + rise), [1.0, 0.0, 0.0, 1.0]));
                s += a * 100.0 / 110.0;
            }
            let spacing = path_spacing(&line_layout(&advances, &glyphs, ""), PathEffect::StairStep);
            assert!((spacing - 10.0).abs() < 1e-6, "{rise}: {spacing}");
        }
        // Two glyphs say nothing of how the path turns.
        let two = line_layout(&advances[..2], &[(Point::new(0.0, 0.0), [1.0, 0.0, 0.0, 1.0]), (Point::new(30.0, 5.0), [1.0, 0.0, 0.0, 1.0])], "");
        assert_eq!(path_spacing(&two, PathEffect::StairStep), 0.0);
    }

    /// Stair Step's spacing comes from the glyphs' origins and ends: their matrices aren't read.
    #[test]
    fn stair_step_spacing_skips_glyph_matrices() {
        let spacing = |matrix: &str| {
            let layout = format!("/0 << /99 /G /21 << /1 [ 0 10 20 ] /2 [ 0 1 4 ] /4 [ 0 12 24 36 ] {matrix} >> >>");
            let layout = read(layout.as_bytes()).unwrap();
            numbers_read(|| path_spacing(&layout, PathEffect::StairStep))
        };
        let matrix = format!("/3 [ {} ]", "1 0 0 1 0 0 ".repeat(10_000));
        assert_eq!(spacing(&matrix), spacing(""));
    }

    /// With Ascender (baselines 20 towards the feet), glyphs facing left lie outside the path and
    /// glyphs facing right inside it. The pair either side of where the path runs straight up is left
    /// out, and the others give spacing 10.
    #[test]
    fn aligned_3d_ribbon_type_leaves_out_the_pair_where_the_path_turns_back() {
        let advances = [20.0, 30.0, 10.0, 25.0, 20.0];
        let mut angle = std::f64::consts::PI - 0.5;
        let mut glyphs = vec![];
        for (i, a) in advances.iter().enumerate() {
            if i > 0 {
                angle += (advances[i - 1] + a) * 0.5 / 110.0;
            }
            let along = kurbo::Vec2::new(-angle.sin(), angle.cos());
            let side = if along.x < 0.0 { -1.0 } else { 1.0 };
            let radius = 100.0 - 20.0 * side;
            glyphs.push((Point::new(radius * angle.cos(), radius * angle.sin()), [side, 0.0, -along.y * side, along.x * side]));
        }
        let sides: Vec<f64> = glyphs.iter().map(|(_, m)| m[0]).collect();
        assert_eq!(sides, [-1.0, -1.0, -1.0, 1.0, 1.0]);
        let spacing = path_spacing(&line_layout(&advances, &glyphs, "/0 << /0 [ 0 20 ] >>"), PathEffect::Ribbon3d);
        assert!((spacing - 10.0).abs() < 1e-6, "{spacing}");
    }

    /// The leading of the text object a story comes in as.
    fn leading_of(story: &Story) -> Option<f64> {
        let node = story.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY)?;
        match &node.kind {
            NodeKind::Text(t) => t.runs.first().and_then(|r| r.style.leading),
            _ => None,
        }
    }

    /// The baselines of the text object `story` comes in as, laid out.
    fn baselines_of(story: &Story) -> Vec<f64> {
        let Some(node) = story.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY) else { return vec![] };
        let NodeKind::Text(t) = &node.kind else { return vec![] };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).baselines().iter().map(|b| b.0.y).collect()
    }

    /// Auto leading stays auto: each line takes the paragraph's share of the largest type on it, as
    /// the file's own layout does, not the distance between the first two lines for every line. A
    /// 15 pt heading over 10 pt type at 120%: 18 pt between the heading's lines, then 12 pt.
    #[test]
    fn auto_leading_follows_the_size_of_each_line() {
        let mut s = story("Big\x03Bigger\rsmall\r", &[0.0, 18.0, 30.0], &Para::default());
        let base = s.runs[0].1.clone();
        s.runs = vec![(11, Style { size: 15.0, ..base.clone() }), (6, Style { size: 10.0, ..base })];
        assert_eq!(leading_of(&s), None);
        let ys = baselines_of(&s);
        assert_eq!(ys.len(), 3, "{ys:?}");
        assert!(((ys[1] - ys[0]).abs() - 18.0).abs() < 1e-6, "{ys:?}");
        assert!(((ys[2] - ys[1]).abs() - 12.0).abs() < 1e-6, "{ys:?}");
        // At a share the paragraph sets (key 7) of 150%: 22.5 pt, then 15 pt.
        let share = Para { auto_leading: Some(1.5), ..Para::default() };
        s.paras = s.paras.iter().map(|(n, _)| (*n, share.clone())).collect();
        let ys = baselines_of(&s);
        assert!(((ys[1] - ys[0]).abs() - 22.5).abs() < 1e-6, "{ys:?}");
        assert!(((ys[2] - ys[1]).abs() - 15.0).abs() < 1e-6, "{ys:?}");
    }

    #[test]
    fn leading_leaves_out_the_space_between_paragraphs_that_the_lines_already_have() {
        // Lines 10.6 apart that are three paragraphs with 5 less after each: auto leading (15.6) less 5.
        let para = Para { space_after: -5.0, ..Para::default() };
        // The text object keeps auto leading and the spacing, so its lines are where the file's are.
        let s = story("one\rtwo\rthree\r", &[0.0, 10.6, 21.2], &para);
        assert_eq!(leading_of(&s), None);
        let ys = baselines_of(&s);
        assert!(ys.len() == 3 && ys.windows(2).all(|w| ((w[1] - w[0]).abs() - 10.6).abs() < 1e-6), "{ys:?}");
        // Space after and space before both count.
        let para = Para { space_after: 4.0, space_before: 2.0, ..Para::default() };
        let ys = baselines_of(&story("one\rtwo\r", &[0.0, 21.6], &para));
        assert!(((ys[1] - ys[0]).abs() - 21.6).abs() < 1e-6, "{ys:?}");
    }

    /// #2031: a Large Canvas editing copy measures its text document in its art's units, a tenth
    /// of the page's: the story's size and leading reach the page through `to_doc`'s scale.
    #[test]
    fn a_story_in_a_scaled_art_space_keeps_its_size_and_leading() {
        let s = story("one\rtwo\r", &[0.0, 15.6], &Para::default());
        // A copy written at 1:10 (see `ai::read::ensure_space`): its art's units reach the
        // document, 100 points to the page, through `to_doc`'s scale.
        let to_doc = Affine::scale(10.0) * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let t = match s.node(NodeId(1), 0, (0.0, 0.0), to_doc).unwrap().kind {
            NodeKind::Text(t) => t,
            _ => panic!("not text"),
        };
        assert_eq!(t.runs[0].style.size, 130.0, "13 pt at the page's scale");
        assert_eq!(t.runs[0].style.leading, None, "auto leading: 120% of its size at the page's scale");
        assert_eq!(t.para.justification.auto_leading, 120.0);
    }

    #[test]
    fn leading_between_lines_of_a_paragraph_is_their_distance() {
        // A line break inside a paragraph has no paragraph spacing between its lines.
        let para = Para { space_after: -5.0, space_before: 3.0, ..Para::default() };
        let ys = baselines_of(&story("one\x03two\x03three\r", &[0.0, 15.6, 31.2], &para));
        assert!(ys.len() == 3 && ys.windows(2).all(|w| ((w[1] - w[0]).abs() - 15.6).abs() < 1e-6), "{ys:?}");
        // One line.
        assert_eq!(baselines_of(&story("one\r", &[0.0], &Para::default())).len(), 1);
    }

    /// The lines a story's layout holds end where their segments' character counts say, a hyphen
    /// the layout adds only where it splits a word. Counts that don't agree with the text (one is
    /// missing, they run past it, or a line runs on past a paragraph's end) are left out whole.
    #[test]
    fn a_layouts_lines_end_where_its_counts_say() {
        let read_lines = |lines: &[&str], text: &str| {
            let nodes: Vec<Val> = lines.iter().map(|segs| read(format!("/99 /L /6 [ {segs} ]").as_bytes()).unwrap()).collect();
            laid_out_lines(&nodes.iter().collect::<Vec<_>>(), text)
        };
        let seg = |n: &str| format!("<< /99 /S /15 << /0 {n} >> >>");
        let text = "Rivers run north\rto sea\r";
        let (a, b, c, d) = (seg("7"), seg("6 /2 1"), seg("4"), seg("7 /2 1"));
        assert_eq!(read_lines(&[&a, &b, &c, &d], text), [(7, false), (13, true), (17, false), (24, false)]);
        // A soft hyphen a line wraps at is drawn, whatever the count of hyphens; one that ends its
        // paragraph isn't.
        assert_eq!(read_lines(&[&seg("3"), &seg("6")], "co\u{ad}opera\r"), [(3, true), (9, false)]);
        assert_eq!(read_lines(&[&seg("4"), &seg("4")], "co\u{ad}\rsea\r"), [(4, false), (8, false)]);
        // An accented letter before the hyphen, in one character or two.
        assert_eq!(read_lines(&[&seg("2 /2 1"), &seg("7")], "r\u{e9}action\r"), [(2, true), (9, false)]);
        assert_eq!(read_lines(&[&seg("3 /2 1"), &seg("7")], "re\u{301}action\r"), [(3, true), (10, false)]);
        // Two segments beside an object the line wraps round, and lines the frame has no room for.
        assert_eq!(read_lines(&[&format!("{a} {b}")], text), [(7, false), (13, true)]);
        for bad in [&["<< /99 /S >>"][..], &[&seg("0")], &[&seg("1.5")], &[&seg("20")], &[&a, &seg("99")]] {
            assert_eq!(read_lines(bad, text), [], "{bad:?}");
        }
    }

    /// Area type keeps the breaks inside its paragraphs, in the bytes of its text; type of paragraphs
    /// of a line each in an upright box, and point type, has none to keep.
    #[test]
    fn area_type_keeps_the_lines_its_file_laid_out() {
        let kept = |text: &str, laid_out: &[(usize, bool)], frame: FrameKind| {
            let mut s = story(text, &[0.0], &Para::default());
            s.frames = vec![frame];
            s.laid_out = laid_out.to_vec();
            let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not text") };
            t.source_lines.map(|l| (l.ends, l.hyphens))
        };
        let area = || FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX);
        let lines = [(6, false), (11, true), (15, false), (18, false)];
        // The é takes two bytes, and the last paragraph's end isn't in the text.
        assert_eq!(kept("Caf\u{e9}s openings\rto\r", &lines, area()), Some((vec![7, 12, 16, 18], vec![12])));
        assert_eq!(kept("one\rtwo\r", &[(4, false), (8, false)], area()), None);
        assert_eq!(kept("one two\r", &[(4, false), (8, false)], FrameKind::Point(NO_MATRIX)), None);
        // In a round frame a line of its own is kept too.
        let round = FrameKind::Area(circle(), AreaFrame::default(), NO_MATRIX);
        assert_eq!(kept("one\r", &[(4, false)], round), Some((vec![3], vec![])));
    }

    /// Files VectorCraft saved before it wrote the composer give paragraphs none: the lines kept from
    /// them say so, and those of a paragraph with either composer don't.
    #[test]
    fn kept_lines_tell_that_the_file_gives_no_composer() {
        for (every_line, unset) in [(None, true), (Some(false), false), (Some(true), false)] {
            let mut s = story("one two\r", &[0.0], &Para { every_line, ..Para::default() });
            s.frames = vec![FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX)];
            s.laid_out = vec![(4, false), (8, false)];
            let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not text") };
            assert_eq!(t.source_lines.map(|l| l.composer_unset), Some(unset), "{every_line:?}");
        }
    }

    /// A line of the layout with one segment: its counts, and its glyph strike's other keys.
    fn laid_line(counts: &str, glyphs: &str) -> Val {
        read(format!("/99 /L /6 [ << /99 /S /15 << {counts} >> /6 [ << /99 /G {glyphs} >> ] >> ]").as_bytes()).unwrap()
    }

    /// The spaces of a layout go to the characters they follow, past a tab of three glyphs and a
    /// hyphen the line adds. A tab's width is skipped, and tightening alone leaves kerning unknown.
    #[test]
    fn a_layouts_spaces_follow_its_characters() {
        use SpacingAdjustment::{Fixed, Kerning, Unknown};
        let spacing = |lines: &[Val], text: &str| glyph_spacing(&lines.iter().collect::<Vec<_>>(), text);
        let space = |char, adjustment| LaidSpace { char, adjustment };
        // "A", a tab, "VA" and a hyphen, then "V\r".
        let first = laid_line(
            "/0 4 /1 [ << /0 2 /1 1 /2 3 >> << /0 2 /1 3 /2 2 >> ] /2 1",
            "/5 [ 9 3 3 3 9 9 9 ] /6 << /0 [ << /3 -1.5 >> << /4 30 >> << /3 0.25 /7 0.125 >> << >> ] /1 [ 1 3 1 2 ] >>",
        );
        let second = laid_line("/0 2", "/21 << /0 [ 9 3 ] >> /6 << /0 [ << /3 2 /6 true >> << /3 1 >> ] /1 [ 1 1 ] >>");
        let whole = spacing(&[first.clone(), second.clone()], "A\tVAV\r").unwrap();
        assert!(whole.separate);
        assert_eq!(whole.spaces, [space(0, Fixed(-1.5)), space(2, Kerning(0.125)), space(3, Unknown), space(4, Unknown), space(5, Fixed(1.0))]);
        // The kerning by itself counts at 0 too, and beside tightening the fixed space also has.
        let kerned = laid_line("/0 2", "/5 [ 9 9 ] /6 << /0 [ << /3 2 /7 0 >> << /3 1 /6 true /7 0.5 >> ] /1 [ 1 1 ] >>");
        assert_eq!(spacing(&[kerned], "AV").unwrap().spaces, [space(0, Kerning(0.0)), space(1, Kerning(0.5))]);
        // Two characters drawn with one glyph.
        let ligature = spacing(&[laid_line("/0 4 /1 [ << /0 1 /1 1 /2 2 >> ]", "/5 [ 9 9 9 ] /6 << /0 [ << /3 1 >> ] /1 [ 2 ] >>")], "Afin").unwrap();
        assert!(!ligature.separate);
        assert_eq!(ligature.spaces, [space(0, Fixed(1.0)), space(2, Fixed(1.0))]);
        // Lines that hold part of the story, more than it, or other glyphs than they count.
        assert_eq!(spacing(std::slice::from_ref(&first), "A\tVAV\r"), None);
        assert_eq!(spacing(&[first, second], "A\tVAV"), None);
        assert_eq!(spacing(&[laid_line("/0 3", "/5 [ 9 9 ]")], "AVA"), None);
        assert_eq!(spacing(&[laid_line("/0 2 /1 [ << /0 2 /1 0 /2 1000000000 >> ]", "/5 [ 9 9 ]")], "AV"), None);
        for malformed in ["/5 [ 9 9 ] /6 << /0 [ << /7 1 >> << /7 2 >> ] /1 [ 1 ] >>", "/5 [ 9 9 ] /6 << /0 [ << /7 1 >> ] /1 [ 1000000000 ] >>"] {
            assert_eq!(spacing(&[laid_line("/0 2", malformed)], "AV"), None, "{malformed}");
        }
    }

    #[test]
    fn optical_kerning_at_line_ends_needs_its_own_adjustment() {
        let first = read(
            b"/99 /L /6 [ << /99 /S /15 << /0 1 >> /6 [ << /99 /G /5 [ 9 ] >> ] >> \
              << /99 /S /15 << /0 2 >> /6 [ << /99 /G /5 [ 9 9 ] /6 << /0 [ << >> << /3 1 >> ] /1 [ 1 1 ] >> >> ] >> ]",
        )
        .unwrap();
        let second = laid_line("/0 1", "/5 [ 9 ] /6 << /0 [ << /3 2 /7 0.5 >> ] /1 [ 1 ] >>");
        let third = laid_line("/0 1", "/5 [ 9 ]");
        let last = laid_line("/0 2", "/5 [ 9 3 ]");
        let text = "ÉVAVAX\r";
        let spacing = glyph_spacing(&[&first, &second, &third, &last], text).unwrap();
        let mut s = story(text, &[0.0], &Para::default());
        s.runs[0].1.auto_kerning = AutoKerning::Optical;
        s.runs[0].1.size = 20.0;
        let plain = text.strip_suffix('\r').unwrap();
        let optical = s.optical_spaces(&spacing.spaces, plain).unwrap();
        // The É ends a segment inside its line, which tells no more than the end of a line does.
        assert_eq!(optical.unknown, [0, 3, 5]);
        assert_eq!([0, 2, 3, 4, 5, 6].map(|byte| optical.after(byte)), [None, Some(0.0), None, Some(25.0), None, Some(0.0)]);
        // The penultimate line end also has manual kerning, as does the last printable letter.
        s.kerns = vec![(4, None), (2, Some(30.0)), (1, None)];
        assert_eq!(s.optical_spaces(&spacing.spaces, plain), Some(optical));
    }

    /// Where a line wraps round an object, each of its segments ends as a line does: only kerning
    /// given by itself holds there.
    #[test]
    fn a_segment_end_inside_a_line_keeps_only_its_own_kerning() {
        use SpacingAdjustment::{Fixed, Kerning, Unknown};
        for (adjustment, expected) in [("", Unknown), ("/3 2", Unknown), ("/3 2 /6 true", Unknown), ("/3 2 /7 0.5", Kerning(0.5))] {
            let line = format!(
                "/99 /L /6 [ << /99 /S /15 << /0 2 >> /6 [ << /99 /G /5 [ 9 9 ] /6 << /0 [ << /3 1 >> << {adjustment} >> ] /1 [ 1 1 ] >> >> ] >> \
                 << /99 /S /15 << /0 2 >> /6 [ << /99 /G /5 [ 9 3 ] >> ] >> ]"
            );
            let line = read(line.as_bytes()).unwrap();
            let spaces = glyph_spacing(&[&line], "AVA\r").unwrap().spaces;
            let expected = [LaidSpace { char: 0, adjustment: Fixed(1.0) }, LaidSpace { char: 1, adjustment: expected }];
            assert_eq!(spaces, expected, "{adjustment}");
        }
    }

    #[test]
    fn optical_kerning_uses_the_last_style_after_the_runs_end() {
        let mut s = story("XAVA\r", &[0.0], &Para::default());
        let first = s.runs[0].1.clone();
        let last = Style { auto_kerning: AutoKerning::Optical, size: 20.0, tracking: 20.0, ..first.clone() };
        s.runs = vec![(1, first), (1, last)];
        s.spacing = Some(GlyphSpacing { separate: true, spaces: vec![LaidSpace { char: 2, adjustment: SpacingAdjustment::Fixed(1.0) }] });
        let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
        let NodeKind::Text(t) = node.kind else { panic!("not text") };
        let optical = t.source_spacing_in_use().and_then(|s| s.optical.as_ref()).unwrap();
        assert_eq!(optical.after(2), Some(30.0));
    }

    #[test]
    fn a_glyph_with_combining_marks_does_not_indicate_a_ligature() {
        let line = laid_line("/0 5 /1 [ << /0 1 /1 0 /2 3 >> ]", "/5 [ 9 9 9 ]");
        assert!(glyph_spacing(&[&line], "e\u{301}\u{323}fi").unwrap().separate);
        assert!(!glyph_spacing(&[&line], "ffifi").unwrap().separate);
    }

    /// Optical kerning keeps the file's spaces, as shares of the size and without the tracking they
    /// hold. Manual kerning and tightening alone leave the Optical kerning unknown.
    #[test]
    fn type_keeps_the_optical_kerning_and_separate_letters_of_its_file() {
        use SpacingAdjustment::{Fixed, Kerning, Unknown};
        let read_type = |text: &str, spaces: Vec<LaidSpace>, edit: fn(&mut Story)| {
            let mut s = story(text, &[0.0], &Para::default());
            s.runs[0].1 = Style { auto_kerning: AutoKerning::Optical, size: 20.0, ..s.runs[0].1.clone() };
            s.spacing = Some(GlyphSpacing { separate: true, spaces });
            edit(&mut s);
            let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not text") };
            t.source_spacing_in_use().map(|s| (s.optical.clone(), s.separate))
        };
        let space = |char, adjustment| LaidSpace { char, adjustment };
        let spaces = || vec![space(0, Fixed(-1.242)), space(1, Kerning(-1.0)), space(2, Fixed(0.1)), space(3, Fixed(0.5))];
        let optical = |spaces: &[(usize, f64)], unknown: &[usize]| Some(OpticalSpacing { spaces: spaces.to_vec(), unknown: unknown.to_vec() });
        // The É takes two bytes, and the last space is after the `\r` that ends the story.
        assert_eq!(read_type("ÉVA\r", spaces(), |_| {}), Some((optical(&[(0, -62.1), (2, -50.0), (3, 5.0)], &[]), false)));
        // A tracking of 100 is 2 of each space that isn't the kerning alone.
        let tracked = read_type("ÉVA\r", spaces(), |s| s.runs[0].1.tracking = 100.0);
        assert_eq!(tracked, Some((optical(&[(0, -162.1), (2, -50.0), (3, -95.0)], &[]), false)));
        let manual = read_type("ÉVA\r", spaces(), |s| s.kerns = vec![(1, None), (1, Some(30.0)), (2, None)]);
        assert_eq!(manual, Some((optical(&[(0, -62.1), (3, 5.0)], &[2]), false)));
        let tightened = read_type("ÉVAfi\r", vec![space(0, Unknown), space(2, Unknown)], |s| {
            s.kerns = vec![(1, None), (1, Some(30.0)), (1, Some(50.0)), (3, None)];
        });
        let (spacing, separate) = tightened.unwrap();
        assert!(separate);
        let spacing = spacing.unwrap();
        assert_eq!(spacing.unknown, [0, 2, 3]);
        assert_eq!([0, 2, 3, 4].map(|byte| spacing.after(byte)), [None, None, None, Some(0.0)]);
        let out_of_range = read_type("ÉVA\r", vec![space(1, Kerning(f64::MAX))], |_| {});
        assert_eq!(out_of_range, Some((optical(&[], &[2]), false)));
        assert_eq!(read_type("ÉVA\r", spaces(), |s| s.runs[0].1.h_scale = 0.5), None);
        assert_eq!(read_type("ÉVA\r", spaces(), |s| s.runs[0].1.auto_kerning = AutoKerning::Metrics), None);
        // A layout without spaces gives that the type has none.
        assert_eq!(read_type("office\r", vec![], |_| {}), Some((optical(&[], &[]), true)));
        assert_eq!(read_type("office\r", vec![], |s| s.runs[0].1.auto_kerning = AutoKerning::Metrics), Some((None, true)));
        let joined = read_type("office\r", vec![], |s| s.spacing = Some(GlyphSpacing::default()));
        assert_eq!(joined, Some((optical(&[], &[]), false)));
        // A thread's first frame doesn't tell which characters the others have.
        assert_eq!(read_type("office\r", vec![], |s| s.frames.push(FrameKind::Point(NO_MATRIX))), None);
    }

    /// Automatic kerning (key 11 at 1, or no key) sets East Asian characters on their proportional
    /// widths. The other methods don't, and a run of other characters has nothing to set.
    #[test]
    fn automatic_kerning_sets_east_asian_characters_on_their_proportional_widths() {
        let read_run = |text: &str, key: Option<f64>| {
            let mut s = story(text, &[0.0], &Para::default());
            s.runs[0].1.auto_kerning = auto_kerning(key.map(Val::Num).as_ref());
            let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = node.kind else { panic!("not text") };
            let [run] = t.runs.as_slice() else { panic!("one run: {:?}", t.runs) };
            (run.style.proportional_metrics, run.style.kerning, run.style.optical_kerning)
        };
        for (key, read) in [
            (None, (true, None, false)),
            (Some(1.0), (true, None, false)),
            (Some(0.0), (false, Some(0.0), false)),
            (Some(2.0), (false, None, true)),
            (Some(3.0), (false, None, false)),
        ] {
            assert_eq!(read_run("「かな」\r", key), read, "{key:?}");
        }
        assert_eq!(read_run("Kana\r", Some(1.0)), (false, None, false));
    }

    /// Font records resolve by their full names, while runs keep the fallback from the first 256 bytes.
    #[test]
    fn a_long_font_name_is_cut_short_in_the_runs_it_sets() {
        use crate::import::tests_native::{native_with_text, text_document};
        for (length, kept) in [(256, 256), (257, 256), (100_000, 256)] {
            let name = "x".repeat(length);
            let other = format!("{}-Bold", &name[..kept]);
            let records = format!("<< /0 << /0 << /0 ({name}) >> >> >> << /0 << /0 << /0 ({other}) >> >> >>");
            let mut document =
                text_document(&[("Harbor\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replacen("<< /0 << /0 << /0 (Helvetica) >> >> >>", &records, 1);
            while native_with_text("", &document).contains("\n%>\n") {
                document.push('\n');
            }
            let texts = Texts::read(native_with_text("", &document).as_bytes()).unwrap();
            let [first, second] = texts.fonts.as_slice() else { panic!("expected two font records") };
            assert_eq!(first.name, name);
            assert_eq!(second.name, other);
            assert!(!Arc::ptr_eq(&first.font, &second.font), "distinct names resolve separately");
            assert_eq!(first.font(), second.font(), "both fallbacks use the same capped name");
            let story = texts.story(0).unwrap();
            assert_eq!(story.font_names_cut(), length > kept, "{length} bytes");
            let node = story.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
            let NodeKind::Text(t) = &node.kind else { panic!("not text") };
            let families: Vec<usize> = t.runs.iter().map(|r| r.style.font_family.len()).collect();
            assert_eq!(families, [kept], "{length} bytes");
        }
    }

    /// A document written by name (version 11) keeps its lines' ends and spaces as one written by
    /// number does.
    #[test]
    fn a_layout_written_by_name_ends_its_lines_and_spaces_its_type() {
        let texts = Texts::read(
            crate::import::tests_native::native_with_text(
                "",
                "/DocumentResources << /FontSet << /Resources [ ] >> /TextFrameSet << /Resources [ << /Resource << /Point [ 0 0 ] \
                 /Data << /Type 0 >> >> >> ] >> >> /DocumentObjects << /OriginalNormalStyleFeatures << /FontSize 12 >> /TextObjects [ << /Model << /Text (AVA\\r) /StyleRun << /RunArray [ << /RunData << /StyleSheet << \
                 /Features << /FontSize 20 /AutoKern 2 >> >> >> /Length 4 >> ] >> >> /View << /Frames [ << /Resource 0 >> ] \
                 /Strikes [ << /StreamTag /FrameStrike /Children [ << /StreamTag /LineStrike /Children [ << /StreamTag /Segment \
                 /Mapping << /CharacterCount 4 /GlyphCount 0 >> /Children [ << /StreamTag /GlyphStrike /Glyphs [ 1 2 1 3 ] \
                 /GlyphAdjustments << /Data [ << /BackFixed -1.242 >> << >> ] /RunLengths [ 1 3 ] >> >> ] >> ] >> ] >> ] >> >> ] >>",
            )
            .as_bytes(),
        )
        .unwrap();
        let story = texts.story(0).unwrap();
        assert_eq!(story.laid_out, [(4, false)]);
        let spaces = vec![LaidSpace { char: 0, adjustment: SpacingAdjustment::Fixed(-1.242) }];
        assert_eq!(story.spacing, Some(GlyphSpacing { separate: true, spaces }));
    }

    /// A `\x03` ends a line inside its paragraph: it comes in as a forced line break, and the
    /// paragraph's style runs over it to the paragraph's end.
    #[test]
    fn a_soft_return_is_a_line_break_in_its_paragraph() {
        let para = Para { space_before: 4.0, space_after: 2.0, first_indent: 6.0, ..Para::default() };
        let mut s = story("A\x03B\rC\r", &[0.0, 15.6, 31.2], &para);
        s.paras[1].1 = Para { left_indent: 3.0, ..para.clone() };
        let node = s.node(NodeId(1), 0, (0.0, 0.0), Affine::IDENTITY).unwrap();
        let NodeKind::Text(t) = &node.kind else { panic!("not text") };
        assert_eq!(t.plain_text(), "A\u{2028}B\nC");
        assert_eq!(t.paras.len(), 2, "{:?}", t.paras);
        assert_eq!((t.paras[0].first_line_indent, t.paras[0].left_indent, t.paras[0].space_before), (6.0, 0.0, 4.0));
        assert_eq!((t.paras[1].first_line_indent, t.paras[1].left_indent), (6.0, 3.0));
    }

    #[test]
    fn a_frame_too_short_for_its_first_line_is_made_taller() {
        // A heading in a frame as tall as its size: a line of the font it shows in here is taller.
        let s = story("Heading\r", &[0.0], &Para::default());
        let area = |height: f64| {
            let mut t = TextObject::point(Point::ZERO, "Heading", CharStyle { size: 13.0, ..CharStyle::default() });
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 210.0, 20.0 + height)) };
            t
        };
        let height =
            |t: &TextObject| if let TextKind::Area { frame } = &t.kind { frame.bounds().map(|b| (b.x0, b.y0, b.x1, b.height())) } else { None };
        let lines = |t: &TextObject| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines.len();
        let mut t = area(13.0);
        assert_eq!(lines(&t), 0, "nothing of it shows");
        assert!(s.fit_first_line(&mut t));
        let (x0, y0, x1, h) = height(&t).unwrap();
        assert!((x0, y0, x1) == (10.0, 20.0, 210.0) && h > 13.0 && h < 26.0, "taller from its top: {h}");
        assert_eq!(lines(&t), 1);
        // A frame that holds the line stays as it is; so does one the file lays no line out in
        // (its type is overset in the file too).
        let mut t = area(40.0);
        assert!(!s.fit_first_line(&mut t) && height(&t).unwrap().3 == 40.0);
        let mut t = area(13.0);
        assert!(!story("Heading\r", &[], &Para::default()).fit_first_line(&mut t) && height(&t).unwrap().3 == 13.0);
    }

    /// The file sets three lines in a frame whose third line's descent passes its bottom: the frame
    /// grows from its bottom so the third shows. The story's first frame has to be area type, and in a
    /// threaded story the frame takes no text the file has in the next one.
    #[test]
    fn the_last_lines_the_file_sets_in_its_frame_show() {
        let db = vectorcraft_text::FontDb::global();
        let area = |height: f64| {
            let mut t = TextObject::point(Point::ZERO, "one\ntwo\nthree", CharStyle { size: 13.0, ..CharStyle::default() });
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 210.0, 20.0 + height)) };
            t
        };
        let tall = vectorcraft_text::layout(db, &area(400.0));
        let third = &tall.lines[2];
        let mut t = area(third.baseline - 20.0 + third.descent / 2.0);
        assert_eq!(vectorcraft_text::layout(db, &t).lines.len(), 2);
        let mut s = story("one\rtwo\rthree\r", &[0.0, 15.6, 31.2], &Para::default());
        // A point-type frame (the helper's) isn't fitted.
        assert!(!s.fit_last_lines(&mut t));
        s.frames = vec![FrameKind::Area(vec![], AreaFrame::default(), NO_MATRIX)];
        assert!(s.fit_last_lines(&mut t));
        assert_eq!(vectorcraft_text::layout(db, &t).lines.len(), 3);
        // A story threaded through two frames, whose layout doesn't say which characters its lines hold.
        let short = third.baseline - 20.0 + third.descent / 2.0;
        let mut t = area(short);
        s.frames.push(FrameKind::Area(vec![], AreaFrame::default(), NO_MATRIX));
        assert!(!s.fit_last_lines(&mut t));
        // When it does, its lines are the first frame's: that grows by a descent for the third.
        s.laid_out = vec![(4, false), (8, false), (14, false)];
        assert!(s.fit_last_lines(&mut t));
        assert_eq!(vectorcraft_text::layout(db, &t).lines.len(), 3);
        // As many lines as the file's, but the last of them has text the file has in the next frame.
        let mut t = area(short);
        s.laid_out = vec![(2, false), (4, false), (8, false)];
        assert!(!s.fit_last_lines(&mut t));
        assert_eq!(t.kind, area(short).kind);
        // The file's first frame has two lines, and the third flows on into the next frame.
        let mut t = area(short);
        s.laid_out.truncate(2);
        assert!(!s.fit_last_lines(&mut t));
        assert_eq!(t.kind, area(short).kind);
        // The file's first frame ends with "two", on a second line. Here that is on the first line, and the
        // second is the empty paragraph that the file has in the next frame.
        let of = |height: f64| {
            let mut t = area(height);
            t.runs[0].text = "one two\n\nthree".into();
            t
        };
        let tall = vectorcraft_text::layout(db, &of(400.0));
        assert_eq!(tall.lines.len(), 3);
        let second = &tall.lines[1];
        let short = second.baseline - 20.0 + second.descent / 2.0;
        let mut t = of(short);
        s.laid_out = vec![(4, false), (8, false)];
        assert!(!s.fit_last_lines(&mut t));
        assert_eq!(t.kind, of(short).kind);
    }

    /// #2769: the file sets three lines in a frame that is more than a descent too short for them
    /// here (each line a little taller, as CJK type in a fallback font is): the frame grows from its
    /// bottom until they all show, and no further.
    #[test]
    fn a_frame_more_than_a_descent_too_short_for_the_file_s_lines_is_made_taller() {
        let text = "one\rtwo\rthree\r";
        let db = vectorcraft_text::FontDb::global();
        let area = |height: f64| {
            let mut t = TextObject::point(Point::ZERO, "one\ntwo\nthree", CharStyle { size: 13.0, ..CharStyle::default() });
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 210.0, 20.0 + height)) };
            t
        };
        let height = |t: &TextObject| if let TextKind::Area { frame } = &t.kind { frame.bounds().map(|b| (b.y0, b.height())) } else { None };
        let lines = |t: &TextObject| vectorcraft_text::layout(db, t).lines.len();
        let one_frame = |ys: &[f64]| {
            let mut s = story(text, ys, &Para::default());
            s.frames = vec![FrameKind::Area(vec![], AreaFrame::default(), NO_MATRIX)];
            s
        };
        let s = one_frame(&[0.0, 15.6, 31.2]);
        // The least frame height (to a quarter point) that holds all three lines here, and the
        // third line's descent: the frame is short by more than that.
        let full = (1..400).map(|i| i as f64 * 0.25).find(|h| lines(&area(*h)) == 3).unwrap();
        let descent = vectorcraft_text::layout(db, &area(400.0)).lines[2].descent;
        let short = full - descent - 1.0;
        let mut t = area(short);
        assert_eq!(lines(&t), 2, "the last line is cut off");
        assert!(s.fit_last_lines(&mut t));
        let (y0, h) = height(&t).unwrap();
        assert_eq!(lines(&t), 3, "every line shows");
        assert!(y0 == 20.0 && h > full - 0.25 && h < full + 0.5, "taller from its bottom, by what the last line needs: {h} (fits at {full})");
        // A frame the file lays out only two lines in keeps its third line overset, as the file has it.
        let mut t = area(short);
        assert!(!one_frame(&[0.0, 15.6]).fit_last_lines(&mut t));
        assert_eq!(t.kind, area(short).kind);
        // A frame that holds every line stays as it is.
        let mut t = area(full + 5.0);
        assert!(!s.fit_last_lines(&mut t));
        assert_eq!(t.kind, area(full + 5.0).kind);
        // So does the first frame of a story threaded through two: a descent more isn't enough for its
        // third line, and the search for more would take text from the next frame.
        let mut threaded = one_frame(&[0.0, 15.6, 31.2]);
        threaded.frames.push(FrameKind::Area(vec![], AreaFrame::default(), NO_MATRIX));
        threaded.laid_out = vec![(4, false), (8, false), (14, false)];
        let mut t = area(short);
        assert!(!threaded.fit_last_lines(&mut t));
        assert_eq!(t.kind, area(short).kind);
    }

    #[test]
    fn area_type_s_first_line_goes_where_the_file_lays_it_out() {
        // GUARDS: area type's first baseline was the font's ascent below the frame's top, where the
        // file's own layout (and its page) can have it higher: a heading came in lower than the page's.
        let line = |a: (f64, f64), b: (f64, f64)| [a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1];
        let frame = vec![
            line((10.0, 20.0), (210.0, 20.0)),
            line((210.0, 20.0), (210.0, 120.0)),
            line((210.0, 120.0), (10.0, 120.0)),
            line((10.0, 120.0), (10.0, 20.0)),
        ];
        // The canvas is the document here: the art's y up, the document's down.
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let first = |s: &Story| {
            let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
            let placed = s.place_first_line(&mut node, 0, template, to_doc);
            let NodeKind::Text(t) = node.kind else { panic!("area type") };
            let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            (placed, l.lines.first().map(|l| l.baseline), t.area.first_baseline)
        };
        let mut s = story("Heading\r", &[], &Para::default());
        s.frames = vec![FrameKind::Area(frame, AreaFrame::default(), NO_MATRIX)];
        // Where this lays the line out on its own: the file agrees, and nothing changes.
        s.lines = vec![(10.0, 20.0)];
        let (_, Some(own), _) = first(&s) else { panic!("a line") };
        s.lines = vec![(10.0, own)];
        assert_eq!(first(&s), (false, Some(own), vectorcraft_doc::FirstBaseline::Ascent));
        // Higher in the file: there.
        s.lines = vec![(10.0, own - 3.0)];
        let (placed, at, fb) = first(&s);
        assert!(placed && fb == vectorcraft_doc::FirstBaseline::Ascent, "{fb:?}");
        assert!(at.is_some_and(|y| (y - (own - 3.0)).abs() < 1e-6), "{at:?} for {}", own - 3.0);
    }

    /// The file sets a word at the top of a round frame, higher than a whole line has room there, and
    /// the four after it on the next line: the first baseline goes where the file has it, and the
    /// lines the file laid out are kept.
    #[test]
    fn a_round_frame_s_first_line_goes_to_its_top_as_the_file_lays_it_out() {
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let mut s = story("nnn nnn nnn nnn nnn\r", &[-90.7, -75.1], &Para::default());
        s.frames = vec![FrameKind::Area(circle(), AreaFrame::default(), NO_MATRIX)];
        s.laid_out = vec![(4, false), (20, false)];
        let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
        assert!(s.place_first_line(&mut node, 0, template, to_doc));
        let NodeKind::Text(mut t) = node.kind else { panic!("area type") };
        assert_eq!(t.area.first_baseline, vectorcraft_doc::FirstBaseline::Ascent);
        let lines = |t: &TextObject| -> Vec<(usize, i64)> {
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            laid.lines.iter().map(|l| (l.end, (l.baseline * 10.0).round() as i64)).collect()
        };
        assert_eq!(lines(&t), [(4, -907), (19, -751)]);
        // Its lines aren't the file's any more once it is edited, and the first one stays there.
        t.runs[0].text.push_str(" nnn");
        assert!(t.source_lines_in_use().is_none());
        assert_eq!(lines(&t).first(), Some(&(4, -907)));
    }

    #[test]
    fn turned_area_type_s_first_line_is_compared_in_its_own_space() {
        // GUARDS: the file's first line was compared with the layout where it is on the page, not
        // in the turned type's own space: turned area type whose line is where the file has it got
        // a fixed first baseline it doesn't keep.
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let first = |s: &Story| {
            let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
            let placed = s.place_first_line(&mut node, 0, template, to_doc);
            let NodeKind::Text(t) = node.kind else { panic!("area type") };
            let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            (placed, l.lines.first().map(|l| l.baseline), t.area.first_baseline)
        };
        let mut s = story("Heading\r", &[], &Para::default());
        // A quarter turn round the canvas's origin: the frame's own space is the text document's.
        s.frames = vec![area_frame("/2 [ 0 1 -1 0 0 0 ]")];
        s.lines = vec![(10.0, 20.0)];
        let (_, Some(own), _) = first(&s) else { panic!("a line") };
        s.lines = vec![(10.0, own)];
        assert_eq!(first(&s), (false, Some(own), vectorcraft_doc::FirstBaseline::Ascent));
        s.lines = vec![(10.0, own - 3.0)];
        let (placed, at, fb) = first(&s);
        assert!(placed && fb == vectorcraft_doc::FirstBaseline::Ascent, "{fb:?}");
        assert!(at.is_some_and(|y| (y - (own - 3.0)).abs() < 1e-6), "{at:?} for {}", own - 3.0);
    }

    /// A text document's area frame, the rectangle 10, 20 to 210, 120 of the canvas, whose frame
    /// data has `options` besides its kind, written by hand.
    fn area_frame(options: &str) -> FrameKind {
        let line = |a: (f64, f64), b: (f64, f64)| format!("{} {} {} {} {} {} {} {}", a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1);
        let segments = [
            line((10.0, 20.0), (210.0, 20.0)),
            line((210.0, 20.0), (210.0, 120.0)),
            line((210.0, 120.0), (10.0, 120.0)),
            line((10.0, 120.0), (10.0, 20.0)),
        ];
        let doc = format!("/0 << /1 << /0 [ {} ] >> /2 << /0 1 {options} >> >>", segments.join(" "));
        let texts = Texts {
            stories: vec![],
            fonts: vec![],
            defaults: Val::Dict(BTreeMap::new()),
            para_defaults: Val::Dict(BTreeMap::new()),
            char_sheets: vec![],
            char_style_names: vec![],
            para_sheets: vec![],
            para_style_names: vec![],
            frames: vec![read(doc.as_bytes()).unwrap()],
            paints: HashMap::new(),
            default_black: Color::BLACK,
            kinsoku_sets: vec![],
            mojikumi_sets: vec![],
            scripts: Scripts::default(),
        };
        texts.frame(0).unwrap()
    }

    /// The area options of the text object a story of `frames` comes in as at frame `frame`, the
    /// art's units `scale` document points each.
    fn area_of(frames: Vec<FrameKind>, frame: usize, scale: f64) -> vectorcraft_doc::AreaOptions {
        let mut s = story("Some area type\r", &[], &Para::default());
        s.frames = frames;
        let to_doc = Affine::scale(scale) * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let NodeKind::Text(t) = s.node(NodeId(0), frame, (CANVAS_CENTRE, -CANVAS_CENTRE), to_doc).unwrap().kind else { panic!("area type") };
        t.area
    }

    /// The text object a story in the area frame [`area_frame`] makes with `options` comes in as,
    /// or `None`.
    fn area_type(options: &str) -> Option<TextObject> {
        let mut s = story("Some area type\r", &[], &Para::default());
        s.frames = vec![area_frame(options)];
        let to_doc = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        match s.node(NodeId(0), 0, (CANVAS_CENTRE, -CANVAS_CENTRE), to_doc)?.kind {
            NodeKind::Text(t) => Some(*t),
            _ => None,
        }
    }

    /// Width and height of the area frame of `t`, in its own space.
    fn own_frame_size(t: &TextObject) -> (f64, f64) {
        let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type") };
        let r = frame.bounds().unwrap();
        (r.width(), r.height())
    }

    #[test]
    fn turned_area_type_comes_in_turned_with_its_lines_along_its_frame() {
        // GUARDS: area type's frame matrix was left out: a frame turned a quarter came in unturned,
        // its lines across the page where the file runs them down it.
        let plain = area_type("").unwrap();
        let turned = area_type("/2 [ 0 1 -1 0 300 0 ]").unwrap();
        let (w, h) = own_frame_size(&plain);
        assert!(w > h, "{w} by {h}");
        // On the page the frame stands on its end ...
        let page = turned.bounds().unwrap();
        assert!((page.width() - h).abs() < 1e-6 && (page.height() - w).abs() < 1e-6, "{page:?}");
        // ... and in the text's own space, where its lines run, it is as wide as the unturned one.
        let (tw, th) = own_frame_size(&turned);
        assert!((tw - w).abs() < 1e-6 && (th - h).abs() < 1e-6, "{tw} by {th}");
        let along = turned.xf * Point::new(1.0, 0.0) - turned.xf * Point::ZERO;
        assert!(along.x.abs() < 1e-9 && (along.y.abs() - 1.0).abs() < 1e-9, "{along:?}");
        // A turn alone leaves the type's size as it is.
        assert_eq!(turned.runs[0].style.size, plain.runs[0].style.size);
    }

    #[test]
    fn a_scaled_area_frame_scales_its_type() {
        // GUARDS: area type's frame matrix was left out: a frame scaled up came in at its unscaled
        // size.
        let plain = area_type("").unwrap();
        let double = area_type("/2 [ 2 0 0 2 0 0 ]").unwrap();
        assert_eq!(double.runs[0].style.size, plain.runs[0].style.size * 2.0);
        let ((w, h), (dw, dh)) = (own_frame_size(&plain), own_frame_size(&double));
        assert!((dw - 2.0 * w).abs() < 1e-6 && (dh - 2.0 * h).abs() < 1e-6, "{dw} by {dh}");
    }

    /// Every point of the outlines of the glyphs of `t`, as `carry` takes them from its layout's
    /// space.
    fn drawn_points(t: &TextObject, carry: Affine) -> Vec<Point> {
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let ends = |e: &PathEl| match *e {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
            PathEl::QuadTo(a, p) => vec![a, p],
            PathEl::CurveTo(a, b, p) => vec![a, b, p],
            PathEl::ClosePath => vec![],
        };
        laid.glyphs.iter().flat_map(|g| (carry * g.outline.clone()).elements().iter().flat_map(ends).collect::<Vec<_>>()).collect()
    }

    /// How far apart, at most, the glyphs' points of `got` are from those of `want` carried by
    /// `carry` (both made from the same story).
    fn carried_off(want: &TextObject, got: &TextObject, carry: Affine) -> f64 {
        let (want, got) = (drawn_points(want, carry * want.xf), drawn_points(got, got.xf));
        assert!(!want.is_empty() && got.len() == want.len(), "{} points, not {}", got.len(), want.len());
        let apart: Vec<f64> = got.iter().zip(&want).map(|(g, w)| g.distance(*w)).collect();
        assert!(apart.iter().all(|d| d.is_finite()), "{apart:?}");
        apart.into_iter().fold(0.0, f64::max)
    }

    /// The text object point type "type" with the frame matrix `m` comes in as, or `None`.
    fn point_type(m: [f64; 6]) -> Option<TextObject> {
        let mut s = story("type", &[0.0], &Para::default());
        s.frames = vec![FrameKind::Point(m)];
        let to_doc = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        match s.node(NodeId(1), 0, (CANVAS_CENTRE, -CANVAS_CENTRE), to_doc)?.kind {
            NodeKind::Text(t) => Some(*t),
            _ => None,
        }
    }

    #[test]
    fn mirrored_type_draws_as_its_frames_matrix_carries_it() {
        // GUARDS: a frame matrix that mirrors made no type, which lost point type, area type and type
        // on a path where the file has no page to draw it.
        let matrix = |m: [f64; 4]| format!("/2 [ {} {} {} {} 0 0 ]", m[0], m[1], m[2], m[3]);
        // Mirrored across, down and about a slanted line, and mirrored with a stretch.
        for m in [[-1.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, -1.0], [0.6, 0.8, 0.8, -0.6], [-2.0, 0.0, 0.0, 1.0]] {
            let [a, b, c, d] = m;
            let carry = Affine::new([a, b, c, d, 0.0, 0.0]);
            let on_path = |options: &str| (arched_type(options), arched_type(&format!("{} {options}", matrix(m))));
            let kinds = [
                ("point type", (point_type(NO_MATRIX), point_type([a, b, c, d, 0.0, 0.0]))),
                ("area type", (area_type(""), area_type(&matrix(m)))),
                // Spaced round its curve, flipped, and upright on its path's steps.
                ("on a path", on_path("/11 << /0 false /4 30 >>")),
                ("flipped on a path", on_path("/11 << /0 true /4 30 >>")),
                ("stair step", on_path("/11 << /1 3 >>")),
            ];
            for (kind, (plain, mirrored)) in kinds {
                let (plain, mirrored) = (plain.unwrap(), mirrored.unwrap_or_else(|| panic!("{kind} {m:?}: no type")));
                assert!(mirrored.xf.determinant() < 0.0, "{kind} {m:?}: {:?}", mirrored.xf);
                let off = carried_off(&plain, &mirrored, carry);
                assert!(off < 0.05, "{kind} {m:?}: {off} points off");
            }
        }
    }

    #[test]
    fn type_on_a_turned_path_runs_along_the_path_where_the_canvas_has_it() {
        // GUARDS: type on a path's frame matrix was left out: the path of a frame turned a quarter
        // came in unturned.
        let open = [[0.0, 0.0, 30.0, 0.0, 70.0, 0.0, 100.0, 0.0], [100.0, 0.0, 130.0, 0.0, 170.0, 0.0, 200.0, 0.0]];
        let path = |options: &str| {
            let (t, _) = on_path("type", on_path_frame_with(&open, [0.0, 2.0], options).unwrap());
            let vectorcraft_doc::TextKind::OnPath { path, .. } = &t.kind else { panic!("type on a path") };
            path.bounds().unwrap()
        };
        let plain = path("");
        assert!(plain.width() > 100.0 && plain.height() < 1e-6, "{plain:?}");
        let turned = path("/2 [ 0 1 -1 0 0 0 ]");
        assert!(turned.width() < 1e-6 && (turned.height() - plain.width()).abs() < 1e-6, "{turned:?}");
    }

    /// Type on an arch from a quarter of the way along it, in a frame that keeps `options`, as it is
    /// placed on the document, which here has the canvas's own coordinates.
    fn arched_type(options: &str) -> Option<TextObject> {
        let arch = [[0.0, 0.0, 0.0, -80.0, 160.0, -80.0, 160.0, 0.0]];
        let mut st = story("type", &[0.0], &Para::default());
        st.frames = vec![on_path_frame_with(&arch, [0.25, 1.0], options).unwrap()];
        let to_doc = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let mut node = st.node(NodeId(1), 0, (CANVAS_CENTRE, -CANVAS_CENTRE), to_doc)?;
        st.flip_on_path(&mut node, 0);
        st.space_on_path(&mut node, 0, to_doc);
        match node.kind {
            NodeKind::Text(t) => Some(*t),
            _ => None,
        }
    }

    #[test]
    fn stretched_type_on_a_path_draws_as_its_frames_matrix_carries_it() {
        // GUARDS: a frame matrix that stretched the path four times and the type not at all came
        // in with glyphs twice as wide and twice as tall, then as no type at all, which lost it
        // where the file has no page to draw it.
        let glyphs = |t: &TextObject| -> Vec<Rect> {
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            laid.glyphs.iter().map(|g| kurbo::Shape::bounding_box(&(t.xf * g.outline.clone()))).collect()
        };
        for options in ["", "/11 << /0 false /4 30 >>", "/11 << /0 true /4 30 >>"] {
            let plain = arched_type(options).unwrap();
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &plain);
            assert_eq!(laid.glyphs.len(), 4, "{options}");
            // Stretched across and down, slanted, and turned a quarter with a stretch.
            for m in [[4.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 3.0], [1.0, 0.5, 0.0, 1.0], [0.0, 2.0, -1.0, 0.0]] {
                let [a, b, c, d] = m;
                let t = arched_type(&format!("/2 [ {a} {b} {c} {d} 0 0 ] {options}")).unwrap();
                let carried = Affine::new([a, b, c, d, 0.0, 0.0]);
                let want: Vec<Rect> = laid.glyphs.iter().map(|g| kurbo::Shape::bounding_box(&(carried * g.outline.clone()))).collect();
                let got = glyphs(&t);
                assert_eq!(got.len(), want.len(), "{m:?} {options}");
                for (g, w) in got.iter().zip(&want) {
                    let off = [g.x0 - w.x0, g.y0 - w.y0, g.x1 - w.x1, g.y1 - w.y1].into_iter().fold(0.0, |most: f64, v| most.max(v.abs()));
                    assert!(off < 0.05, "{m:?} {options}: {g:?}, not {w:?}");
                }
            }
        }
    }

    #[test]
    fn turned_type_on_a_path_lays_out_against_its_turned_frame() {
        // GUARDS: type on a path turned evenly took no transform whatever its effect, so Skew, 3D
        // Ribbon, Stair Step and Gravity kept the page's upright (or the box of the turned path)
        // where the file keeps the turned frame's.
        let turns = [[0.0, 2.0, -2.0, 0.0], [1.2, 1.6, -1.6, 1.2]];
        let effects = [
            ("skew", "/11 << /1 1 >>", PathEffect::Skew),
            ("3D ribbon", "/11 << /1 2 >>", PathEffect::Ribbon3d),
            ("stair step", "/11 << /1 3 >>", PathEffect::StairStep),
            ("gravity", "/11 << /1 4 >>", PathEffect::Gravity),
        ];
        for (effect, options, kept) in effects {
            let plain = arched_type(options).unwrap();
            for [a, b, c, d] in turns {
                let turned = arched_type(&format!("/2 [ {a} {b} {c} {d} 0 0 ] {options}")).unwrap();
                assert_eq!(turned.path_effect, kept, "{effect}");
                let off = carried_off(&plain, &turned, Affine::new([a, b, c, d, 0.0, 0.0]));
                assert!(off < 0.05, "{effect} {:?}: {off} points off", [a, b, c, d]);
            }
        }
    }

    #[test]
    fn nearly_even_type_on_a_path_takes_no_transform() {
        // GUARDS: a horizontal scale of 0.99999 made no type on a path.
        for even in ["/2 [ 0.99999 0 0 1 0 0 ]", "/2 [ 2 0 0 2 0 0 ]", "/2 [ 0 2 -2 0 0 0 ]"] {
            assert_eq!(arched_type(even).unwrap().xf, Affine::IDENTITY, "{even}");
        }
        assert_ne!(arched_type("/2 [ 1.01 0 0 1 0 0 ]").unwrap().xf, Affine::IDENTITY, "a stretch that shows is kept");
        // Mirrored, it takes the mirror.
        assert_eq!(arched_type("/2 [ 0 1 1 0 0 0 ]").unwrap().xf, Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]));
        // A matrix that flattens the type makes none, nor does one whose stretch is past what a
        // number holds, or one too close to flat to be turned back.
        let close_to_flat = "/2 [ 97.6 27.4 458.71999999999997 128.78 0 0 ]";
        for none in ["/2 [ 1 2 1 2 0 0 ]", "/2 [ 1e160 0 0 1e-160 0 0 ]", close_to_flat] {
            assert!(arched_type(none).is_none(), "{none}");
        }
    }

    #[test]
    fn area_frame_options_are_read() {
        // GUARDS: area type came in with one row, one column and the 18 pt gutter whatever its frame kept.
        let a = area_of(vec![area_frame("/3 2 /4 3 /7 20 /8 24")], 0, 1.0);
        assert_eq!((a.rows, a.columns, a.gutter, a.row_gutter), (2, 3, 24.0, Some(20.0)));
        // The same gutter between rows and columns is one gutter.
        let a = area_of(vec![area_frame("/3 2 /4 3 /7 20 /8 20")], 0, 1.0);
        assert_eq!((a.gutter, a.row_gutter), (20.0, None));
        // Lengths scale with the art's units (a Large Canvas copy measures in tenths of the page).
        let a = area_of(vec![area_frame("/7 2 /8 2.4 /10 << /0 3 /1 3 >>")], 0, 10.0);
        assert!((a.gutter - 24.0).abs() < 1e-9 && a.row_gutter == Some(20.0), "{a:?}");
        assert!((a.first_baseline_min - 30.0).abs() < 1e-9, "{a:?}");
    }

    #[test]
    fn area_frame_first_baseline_kinds_and_minimum_are_read() {
        use vectorcraft_doc::FirstBaseline as F;
        for (code, kind) in [(0, F::Fixed), (2, F::CapHeight), (3, F::Leading), (4, F::XHeight), (5, F::EmBoxHeight)] {
            let a = area_of(vec![area_frame(&format!("/10 << /0 {code} /1 30 >>"))], 0, 2.0);
            assert_eq!((a.first_baseline, a.first_baseline_min), (kind, 60.0), "code {code}");
        }
        // A kind without its own first baseline here, or none known, leaves Ascent.
        for code in ["1", "6", "7", "-1", "2.5", "(x)"] {
            let a = area_of(vec![area_frame(&format!("/10 << /0 {code} /1 30 >>"))], 0, 1.0);
            assert_eq!((a.first_baseline, a.first_baseline_min), (F::Ascent, 0.0), "code {code}");
        }
        // A minimum that can't be read is none.
        let a = area_of(vec![area_frame("/10 << /0 3 /1 -4 >>")], 0, 1.0);
        assert_eq!((a.first_baseline, a.first_baseline_min), (F::Leading, 0.0));
    }

    /// The first text object of a story of `text` in the area frames [`area_frame`] makes with
    /// `frames`, its lines at the heights `ys` of the canvas in the file, and whether any was moved.
    fn placed_area(text: &str, frames: &[&str], ys: &[f64]) -> (bool, TextObject) {
        placed_area_at(text, frames, ys.iter().map(|y| (10.0, *y)).collect())
    }

    /// [`placed_area`] with the places `lines` of the canvas where the file's lines start.
    fn placed_area_at(text: &str, frames: &[&str], lines: Vec<(f64, f64)>) -> (bool, TextObject) {
        placed_paragraphs(text, &Para::default(), frames, lines)
    }

    /// [`placed_area_at`] with paragraphs of the attributes `para`.
    fn placed_paragraphs(text: &str, para: &Para, frames: &[&str], lines: Vec<(f64, f64)>) -> (bool, TextObject) {
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let mut s = story(text, &[], para);
        s.frames = frames.iter().map(|o| area_frame(o)).collect();
        s.lines = lines;
        let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
        let placed = s.place_first_line(&mut node, 0, template, to_doc);
        let NodeKind::Text(t) = node.kind else { panic!("area type") };
        (placed, *t)
    }

    /// The baselines `t` is laid out with.
    fn laid_baselines(t: &TextObject) -> Vec<f64> {
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines.iter().map(|l| l.baseline).collect()
    }

    /// Centered type and type at the bottom in a frame too short for the last of the file's lines: the
    /// frame is made taller and keeps its center or its bottom, and the lines are where the file has
    /// them.
    #[test]
    fn aligned_area_type_keeps_its_baselines_and_edge_when_its_frame_grows() {
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let db = vectorcraft_text::FontDb::global();
        let text = "One\rTwo\rSix\r";
        let (_, roomy) = placed_area(text, &[""], &[]);
        let lines = vectorcraft_text::layout(db, &roomy).lines;
        assert_eq!(lines.len(), 3);
        let end = |i: usize| lines[i].baseline + lines[i].descent;
        let top = roomy.area_frame().unwrap().bounds().unwrap().y0;
        let height = (end(1) + end(2)) * 0.5 - top;

        for (options, center) in [("/13 1", true), ("/13 2", false)] {
            let mut frame = area_frame(options);
            let FrameKind::Area(segments, ..) = &mut frame else { panic!("area frame") };
            for segment in segments {
                for y in segment.iter_mut().skip(1).step_by(2) {
                    *y = top + (*y - top) * height / 100.0;
                }
            }
            let mut s = story(text, &[0.0; 3], &Para::default());
            s.frames = vec![frame];
            let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
            let NodeKind::Text(short) = &node.kind else { panic!("area type") };
            let bounds = |t: &TextObject| t.area_frame().unwrap().bounds().unwrap();
            let before = bounds(short);
            assert_eq!(laid_baselines(short).len(), 2, "{options}");
            let mut grown = TextObject::clone(short);
            assert!(s.fit_last_lines(&mut grown), "{options}");
            let want: Vec<f64> = laid_baselines(&grown).into_iter().map(|y| y + 2.0).collect();
            assert_eq!(want.len(), 3, "{options}");
            s.lines = want.iter().map(|y| (10.0, *y)).collect();

            assert!(s.place_first_line(&mut node, 0, template, to_doc), "{options}");
            let NodeKind::Text(mut t) = node.kind else { panic!("area type") };
            assert!(!s.fit_first_line(&mut t), "{options}");
            assert!(s.fit_last_lines(&mut t), "{options}");
            let at = laid_baselines(&t);
            assert_eq!(at.len(), want.len(), "{options}");
            assert!(at.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{options}: {at:?} for {want:?}");
            let after = bounds(&t);
            let kept = |b: Rect| if center { b.center().y } else { b.y1 };
            assert!(after.height() > before.height() && (kept(after) - kept(before)).abs() < 1e-6, "{options}: {before:?} to {after:?}");
        }
    }

    /// The first line goes where the file has it and the First Baseline its frame keeps stays (Ascent
    /// for one that isn't read). A line whose place its minimum sets stays there, as a fixed one does.
    #[test]
    fn a_first_baseline_the_frame_keeps_stays_with_its_line_where_the_file_has_it() {
        use vectorcraft_doc::FirstBaseline as F;
        for (options, kind) in [
            ("", F::Ascent),
            ("/10 << /0 6 /1 0 >>", F::Ascent),
            ("/10 << /0 2 /1 0 >>", F::CapHeight),
            ("/10 << /0 3 /1 0 >>", F::Leading),
            ("/10 << /0 4 /1 0 >>", F::XHeight),
            ("/10 << /0 5 /1 0 >>", F::EmBoxHeight),
        ] {
            let want = laid_baselines(&placed_area("Heading\r", &[options], &[]).1)[0] - 3.0;
            let (placed, t) = placed_area("Heading\r", &[options], &[want]);
            assert_eq!((placed, t.area.first_baseline, t.area.first_baseline_min), (true, kind, 0.0), "{options}");
            let at = laid_baselines(&t)[0];
            assert!((at - want).abs() < 1e-6, "{options}: {at} for {want}");
        }
        for options in ["/10 << /0 2 /1 30 >>", "/10 << /0 0 /1 30 >>"] {
            let (placed, t) = placed_area("Heading\r", &[options], &[47.0]);
            assert_eq!((placed, t.area.line_shift), (false, None), "{options}");
            let at = laid_baselines(&t)[0];
            assert!((at - 50.0).abs() < 1e-6, "{options}: {at}, 30 below the frame's top at 20");
        }
    }

    /// A first line farther than its ascent from where First Baseline puts it gets a fixed first
    /// baseline where the file has it, when its frame has none of its own; those of the frames after
    /// it don't count. One of its own stays, with the line where it puts it.
    #[test]
    fn a_first_line_far_from_its_first_baseline_is_fixed_where_the_file_has_it() {
        use vectorcraft_doc::FirstBaseline as F;
        let cap = "/10 << /0 2 /1 0 >>";
        for frames in [vec![""], vec!["", cap]] {
            let (placed, t) = placed_area("Heading\r", &frames, &[80.0]);
            assert_eq!((placed, t.area.first_baseline, t.area.line_shift), (true, F::Fixed, None), "{frames:?}");
            let at = laid_baselines(&t)[0];
            assert!((at - 80.0).abs() < 1e-6, "{frames:?}: {at}");
        }
        let (placed, t) = placed_area("Heading\r", &[cap], &[80.0]);
        assert_eq!((placed, t.area.first_baseline, t.area.line_shift), (false, F::CapHeight, None));
        assert_eq!(laid_baselines(&t), laid_baselines(&placed_area("Heading\r", &[cap], &[]).1));
    }

    #[test]
    fn an_area_frame_s_vertical_alignment_is_read() {
        use vectorcraft_doc::VerticalAlign as V;
        for (options, align) in [
            ("", V::Top),
            ("/13 0", V::Top),
            ("/13 1", V::Center),
            ("/13 2", V::Bottom),
            ("/13 3", V::Justify),
            // No alignment that is known.
            ("/13 4", V::Top),
            ("/13 -1", V::Top),
            ("/13 1.5", V::Top),
            ("/13 (1)", V::Top),
        ] {
            assert_eq!(area_of(vec![area_frame(options)], 0, 1.0).vertical_align, align, "{options}");
        }
    }

    /// The lines go where the file has them and the frame's alignment stays: with Center and Bottom all
    /// by as much as the first, with Justify the first and the last each by its own distance. Each row
    /// or column has its own first line. Lines stay where Center and Bottom put them when the file has
    /// one less, or has one in another row or column.
    #[test]
    fn aligned_area_type_s_lines_go_where_the_file_has_them() {
        use vectorcraft_doc::VerticalAlign as V;
        let text = "One\rTwo\rSix\r";
        let own = |options: &str| laid_baselines(&placed_area(text, &[options], &[]).1);
        for (options, align, moves) in [
            ("/13 0", V::Top, [-2.0, -2.0, -2.0]),
            ("/13 1", V::Center, [-2.0, -2.0, -2.0]),
            ("/13 2", V::Bottom, [3.0, 3.0, 3.0]),
            ("/13 3", V::Justify, [-2.0, 0.5, 3.0]),
            ("/13 3", V::Justify, [0.0, 1.5, 3.0]),
            ("/13 3", V::Justify, [-2.0, -1.0, 0.0]),
            ("/3 2 /7 6 /9 5 /13 1", V::Center, [-2.0, -2.0, -2.0]),
            ("/3 2 /7 6 /9 5 /13 3", V::Justify, [-2.0, 0.0, -2.0]),
        ] {
            let want: Vec<f64> = own(options).iter().zip(moves).map(|(y, by)| y + by).collect();
            let (placed, t) = placed_area(text, &[options], &want);
            let kept = (t.area.first_baseline, t.area.vertical_align);
            assert_eq!((placed, kept), (true, (vectorcraft_doc::FirstBaseline::Ascent, align)), "{options}");
            let at = laid_baselines(&t);
            assert_eq!((at.len(), want.len()), (3, 3), "{options}");
            assert!(at.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{options}: {at:?} for {want:?}");
        }
        for (options, below_second) in [("/13 1", None), ("/13 2", None), ("/3 2 /7 6 /9 5 /13 1", Some(7.0))] {
            let own = own(options);
            let mut file = vec![own[0] - 2.0, own[1] - 2.0];
            file.extend(below_second.map(|by| own[1] + by));
            let (placed, t) = placed_area(text, &[options], &file);
            assert_eq!((placed, t.area.line_shift, laid_baselines(&t)), (false, None, own), "{options}");
        }
        // Eight lines in two columns: the file has those of the second there, or beside the first's.
        let (text, options) = ("1\r2\r3\r4\r5\r6\r7\r8\r", "/4 2 /8 18 /13 1");
        let (_, t) = placed_area(text, &[options], &[]);
        let own = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines;
        assert_eq!((own.len(), own[0].region, own[7].region), (8, 0, 1));
        for second in [true, false] {
            let file = own.iter().map(|l| (if second { l.x0 } else { own[0].x0 }, l.baseline - 2.0)).collect();
            assert_eq!(placed_area_at(text, &[options], file).0, second, "in the second column: {second}");
        }
        // Lines with a negative indent start before their column, in the gutter or the column before.
        let hanging = Para { first_indent: -4.0, ..Para::default() };
        for options in ["/4 2 /8 18 /13 1", "/4 2 /8 0 /13 1"] {
            let (_, t) = placed_paragraphs(text, &hanging, &[options], vec![]);
            let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            let own = &lay.lines;
            assert_eq!((own.len(), own[0].region, own[7].region), (8, 0, 1), "{options}");
            assert!(own.iter().all(|l| (l.x0 - lay.frames[l.region].x0 + 4.0).abs() < 1e-6), "{options}: {own:?}");
            for second in [true, false] {
                let file = own.iter().map(|l| (if second { l.x0 } else { own[0].x0 }, l.baseline - 2.0)).collect();
                assert_eq!(placed_paragraphs(text, &hanging, &[options], file).0, second, "{options}, in the second column: {second}");
            }
        }
        // Lines that run on into the second column start in the first: one that starts in the second is
        // another column's in the file.
        let (text, long) = ("One two three four six\r".repeat(8), Para { right_indent: -80.0, ..Para::default() });
        let options = "/4 2 /8 0 /13 1";
        let (_, t) = placed_paragraphs(&text, &long, &[options], vec![]);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let (own, second) = (&lay.lines, lay.frames[1].x0);
        let last = own.iter().filter(|l| l.region == 0).count() - 1;
        assert!(own.len() == 8 && last < 7, "{own:?}");
        assert!(own[last].x1 > second + 1.0, "the first column's last line runs on into the second: {:?}", own[last]);
        for moved in [false, true] {
            let file = own.iter().enumerate().map(|(k, l)| (if moved && k == last { second } else { l.x0 }, l.baseline - 2.0)).collect();
            assert_eq!(placed_paragraphs(&text, &long, &[options], file).0, !moved, "that line in the second column: {moved}");
        }
        // An empty line of right-aligned type starts where its column ends, which is where the second starts.
        let (text, right) = ("1\r2\r\r4\r5\r6\r7\r8\r", Para { justify: 1, ..Para::default() });
        let (_, t) = placed_paragraphs(text, &right, &[options], vec![]);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let own = &lay.lines;
        assert!(own.len() == 8 && own[2].region == 0 && (own[2].x0 - lay.frames[1].x0).abs() < 1e-6, "{own:?}");
        let file = own.iter().map(|l| (l.x0, l.baseline - 2.0)).collect();
        assert!(placed_paragraphs(text, &right, &[options], file).0, "each line in its column");
    }

    /// The lines of vertical type in two parts, one below the other, go where the file has them when each
    /// starts in its part. Without a gutter between the parts, a line that the file starts where the second
    /// part does isn't in the first.
    #[test]
    fn vertical_lines_go_where_the_file_has_them_in_their_parts() {
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let laid = |lines: Vec<(f64, f64)>| {
            let mut s = story(&"1\r".repeat(16), &[], &Para::default());
            s.frames = vec![area_frame("/4 2 /8 0 /13 1")];
            (s.vertical, s.lines) = (true, lines);
            let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
            let placed = s.place_first_line(&mut node, 0, template, to_doc);
            let NodeKind::Text(t) = node.kind else { panic!("area type") };
            (placed, vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t))
        };
        let (_, own) = laid(vec![]);
        let last = own.lines.iter().filter(|l| l.region == 0).count() - 1;
        assert!(own.lines.len() == 16 && last < 15 && own.lines[15].region == 1, "{:?}", own.lines);
        let columns: Vec<Point> = own.baselines().iter().map(|b| b.0).collect();
        for moved in [false, true] {
            // So far down from the anchor, and so far left of it, 2 points further right than here.
            let start = |k: usize, at: Point| if moved && k == last { own.frames[1].y0 } else { at.y };
            let file = columns.iter().enumerate().map(|(k, at)| (start(k, *at), -(at.x + 2.0))).collect();
            let (placed, at) = laid(file);
            assert_eq!(placed, !moved, "that line in the second part: {moved}");
            let by = if moved { 0.0 } else { 2.0 };
            assert!(at.baselines().iter().zip(&columns).all(|(a, b)| (a.0.x - b.x - by).abs() < 1e-6), "{moved}: {:?}", at.baselines());
        }
    }

    /// The first line of justified type goes where the file has it, and the last one stays where Justify
    /// puts it when the file has one line less, or has it farther away than the first one's ascent.
    #[test]
    fn justified_area_type_keeps_its_first_shift_when_the_last_cannot_be_used() {
        let (text, options) = ("One\rTwo\rSix\r", ["/13 3"]);
        let (_, plain) = placed_area(text, &options, &[]);
        let lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &plain).lines;
        let [first, middle, last] = lines.as_slice() else { panic!("three lines: {lines:?}") };
        let first_at = first.baseline - 2.0;
        for file in [vec![first_at, last.baseline + 2.0], vec![first_at, middle.baseline, last.baseline + 1.25 * first.ascent]] {
            let (placed, t) = placed_area(text, &options, &file);
            assert!(placed, "{file:?}");
            let shift = t.area.line_shift.expect("the first line keeps its shift");
            assert!((shift.first + 2.0 / first.ascent).abs() < 1e-6, "{file:?}: {shift:?}");
            assert_eq!(shift.last, 0.0, "{file:?}");
        }
    }

    /// Lines that the file has farther than the first one's ascent from where Center and Bottom put them
    /// stay there, with the frame's First Baseline and alignment.
    #[test]
    fn centered_lines_farther_away_than_their_ascent_stay_centered() {
        use vectorcraft_doc::{FirstBaseline, VerticalAlign};
        let text = "One\rTwo\rSix\r";
        for (options, align) in [("/13 1", VerticalAlign::Center), ("/13 2", VerticalAlign::Bottom)] {
            let (_, plain) = placed_area(text, &[options], &[]);
            let lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &plain).lines;
            assert_eq!(lines.len(), 3, "{align:?}");
            let file: Vec<f64> = lines.iter().map(|l| l.baseline - 1.25 * lines[0].ascent).collect();
            let (placed, t) = placed_area(text, &[options], &file);
            let kept = (t.area.first_baseline, t.area.vertical_align, t.area.line_shift);
            assert_eq!((placed, kept), (false, (FirstBaseline::Ascent, align, None)));
            assert_eq!(laid_baselines(&t), laid_baselines(&plain), "{align:?}");
        }
    }

    /// Type that a file centers in its frame comes in centered, its line where the file has it, and
    /// aligned to the top it has no gap above it. The file centers the em box, whose top is the type's
    /// ascent above the baseline: 9.31 pt for 13 pt type. The line is where the file would have it at
    /// twice the size too.
    #[test]
    fn centered_area_type_has_no_gap_above_it_once_it_is_aligned_to_the_top() {
        use vectorcraft_doc::VerticalAlign;
        // The frame is 100 pt tall, its top at 20.
        let centered = |size: f64| 20.0 + 50.0 + (2.0 * 9.31 / 13.0 - 1.0) * size / 2.0;
        let (placed, t) = placed_area("Heading\r", &["/13 1"], &[centered(13.0)]);
        assert_eq!((placed, t.area.vertical_align, t.area.first_baseline_min), (true, VerticalAlign::Center, 0.0));
        for size in [13.0, 26.0] {
            let mut t = t.clone();
            t.runs[0].style.size = size;
            let at = laid_baselines(&t)[0];
            assert!((at - centered(size)).abs() < 1e-6, "{size} pt: {at} for {}", centered(size));
        }
        for align in [VerticalAlign::Top, VerticalAlign::Bottom, VerticalAlign::Justify] {
            let mut aligned = t.clone();
            aligned.area.vertical_align = align;
            let mut new = aligned.clone();
            new.area.line_shift = None;
            assert_eq!(laid_baselines(&aligned), laid_baselines(&new), "{align:?}: as in a new frame");
        }
        let mut top = t;
        top.area.vertical_align = VerticalAlign::Top;
        let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &top).lines.remove(0);
        assert!((first.baseline - (20.0 + first.ascent)).abs() < 1e-6, "{first:?}");
    }

    #[test]
    fn area_frame_options_that_cannot_be_read_keep_their_defaults() {
        let defaults = vectorcraft_doc::AreaOptions::default();
        let bad = [
            "/3 0 /4 2.5 /7 -1 /8 (x)",
            "/3 NaN /4 inf /7 NaN /8 -inf /10 [ 1 2 ]",
            "/3 (2) /4 [ 3 ] /7 << /0 1 >> /8 true /10 3",
            "/10 << /1 30 >>",
        ];
        for options in bad {
            assert_eq!(area_of(vec![area_frame(options)], 0, 1.0), defaults, "{options}");
        }
        // Too many rows and columns, and too long gutters, are capped.
        let a = area_of(vec![area_frame("/3 1e9 /4 101 /7 1e300 /8 5e4")], 0, 1.0);
        assert_eq!((a.rows, a.columns, a.gutter, a.row_gutter), (100, 100, MAX_AREA_LENGTH, None));
        // The cap holds after the lengths scale with the art's units.
        let a = area_of(vec![area_frame("/7 1e4 /8 2e3 /10 << /0 0 /1 1e4 >>")], 0, 10.0);
        assert_eq!((a.gutter, a.row_gutter, a.first_baseline_min), (MAX_AREA_LENGTH, None, MAX_AREA_LENGTH));
        // One that can be read is read beside one that can't.
        let a = area_of(vec![area_frame("/3 2 /4 -3 /8 12 /7 NaN")], 0, 1.0);
        assert_eq!((a.rows, a.columns, a.gutter, a.row_gutter), (2, 1, 12.0, Some(18.0)));
    }

    /// Area type keeps its frame's inset: its lines start and end that far inside the frame, and
    /// its first line, already where the file has it, isn't moved.
    #[test]
    fn an_area_frame_s_inset_is_read() {
        // GUARDS: the inset was left out, so the lines ran to the frame's edge.
        assert_eq!(area_of(vec![area_frame("/9 8")], 0, 1.0).inset, 8.0);
        // It scales with the art's units, and is capped before and after.
        assert!((area_of(vec![area_frame("/9 0.8")], 0, 10.0).inset - 8.0).abs() < 1e-9);
        assert_eq!(area_of(vec![area_frame("/9 1e300")], 0, 1.0).inset, MAX_AREA_LENGTH);
        assert_eq!(area_of(vec![area_frame("/9 2e3")], 0, 10.0).inset, MAX_AREA_LENGTH);
        for bad in ["/9 -8", "/9 NaN", "/9 inf", "/9 (8)", "/9 [ 8 ]"] {
            assert_eq!(area_of(vec![area_frame(bad)], 0, 1.0).inset, 0.0, "{bad}");
        }
        // Each frame of a thread has its own.
        let frames = vec![area_frame("/9 3"), area_frame("")];
        assert_eq!((area_of(frames.clone(), 0, 1.0).inset, area_of(frames, 1, 1.0).inset), (3.0, 0.0));

        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        let first_line = |options: &str| {
            let NodeKind::Text(t) = area_story(options).node(NodeId(0), 0, template, to_doc).unwrap().kind else { panic!("area type") };
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.first().map(|l| (l.x0, l.baseline)).unwrap()
        };
        let (plain, inset) = (first_line(""), first_line("/9 8"));
        assert!((inset.0 - plain.0 - 8.0).abs() < 1e-6 && (inset.1 - plain.1 - 8.0).abs() < 1e-6, "{plain:?} {inset:?}");
        let mut s = area_story("/9 8");
        s.lines = vec![inset];
        let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
        assert!(!s.place_first_line(&mut node, 0, template, to_doc));

        // An inset that leaves less than a line's height in the frame: it grows, and keeps the inset.
        let mut s = area_story("/9 45");
        s.lines = vec![inset];
        let NodeKind::Text(mut t) = s.node(NodeId(0), 0, template, to_doc).unwrap().kind else { panic!("area type") };
        let height = own_frame_size(&t).1;
        assert!(s.fit_first_line(&mut t));
        assert!(own_frame_size(&t).1 > height && t.area.inset == 45.0, "{:?}", own_frame_size(&t));
        assert_eq!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.len(), 1);
    }

    /// A story of one line in the area frame [`area_frame`] makes with `options`.
    fn area_story(options: &str) -> Story {
        let mut s = story("Heading\r", &[], &Para::default());
        s.frames = vec![area_frame(options)];
        s
    }

    #[test]
    fn area_frame_without_options_comes_in_as_before() {
        assert_eq!(area_of(vec![area_frame("")], 0, 1.0), vectorcraft_doc::AreaOptions::default());
        assert_eq!(area_frame(""), FrameKind::Area(area_segments(), AreaFrame::default(), NO_MATRIX));
    }

    /// The segments [`area_frame`] writes.
    fn area_segments() -> Vec<[f64; 8]> {
        let line = |a: (f64, f64), b: (f64, f64)| [a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1];
        vec![
            line((10.0, 20.0), (210.0, 20.0)),
            line((210.0, 20.0), (210.0, 120.0)),
            line((210.0, 120.0), (10.0, 120.0)),
            line((10.0, 120.0), (10.0, 20.0)),
        ]
    }

    #[test]
    fn each_frame_of_a_thread_keeps_its_own_options() {
        let frames = vec![area_frame("/3 2 /7 10 /8 10 /10 << /0 0 /1 12 >>"), area_frame("/4 3 /7 6 /8 8")];
        let (first, second) = (area_of(frames.clone(), 0, 1.0), area_of(frames, 1, 1.0));
        assert_eq!((first.rows, first.columns, first.gutter, first.row_gutter), (2, 1, 10.0, None));
        assert_eq!((first.first_baseline, first.first_baseline_min), (vectorcraft_doc::FirstBaseline::Fixed, 12.0));
        assert_eq!((second.rows, second.columns, second.gutter, second.row_gutter), (1, 3, 8.0, Some(6.0)));
        assert_eq!(second.first_baseline, vectorcraft_doc::FirstBaseline::Ascent);
    }

    /// Vertical area type: the file's first line is its first column's centre line, so far left of
    /// the frame's right edge; the column goes there.
    #[test]
    fn vertical_area_type_s_first_column_goes_where_the_file_lays_it_out() {
        let line = |a: (f64, f64), b: (f64, f64)| [a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1];
        let frame = vec![
            line((10.0, 20.0), (210.0, 20.0)),
            line((210.0, 20.0), (210.0, 120.0)),
            line((210.0, 120.0), (10.0, 120.0)),
            line((10.0, 120.0), (10.0, 20.0)),
        ];
        let (template, to_doc) = ((CANVAS_CENTRE, -CANVAS_CENTRE), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
        // Whether the first line was placed, the first column's centre line (its x on the document)
        // and the first baseline setting.
        let first = |s: &Story, place: bool| {
            let mut node = s.node(NodeId(0), 0, template, to_doc).unwrap();
            let placed = place && s.place_first_line(&mut node, 0, template, to_doc);
            let NodeKind::Text(t) = node.kind else { panic!("area type") };
            assert!(t.vertical);
            let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
            (placed, l.baselines().first().map(|b| b.0.x), t.area.first_baseline)
        };
        let mut s = story("§§\r", &[], &Para::default());
        s.frames = vec![FrameKind::Area(frame, AreaFrame::default(), NO_MATRIX)];
        s.vertical = true;
        s.anchor = (210.0, 20.0);
        s.lines = vec![(0.0, 0.0)];
        let (_, Some(own), _) = first(&s, false) else { panic!("a column") };
        assert!(own < 210.0 && own > 190.0, "near the right edge: {own}");
        // The file's column where this lays it out on its own (so far left of the anchor, the
        // frame's top right): nothing changes.
        s.lines = vec![(0.0, 210.0 - own)];
        assert_eq!(first(&s, true), (false, Some(own), vectorcraft_doc::FirstBaseline::Ascent));
        // Further right in the file: there.
        s.lines = vec![(0.0, 210.0 - own - 3.0)];
        let (placed, at, fb) = first(&s, true);
        assert!(placed && fb == vectorcraft_doc::FirstBaseline::Ascent, "{fb:?}");
        assert!(at.is_some_and(|x| (x - (own + 3.0)).abs() < 1e-6), "{at:?} for {}", own + 3.0);
        // Scaled characters (a column of another width) go there too.
        s.runs[0].1.v_scale = 2.0;
        s.runs[0].1.h_scale = 2.0;
        s.lines = vec![(0.0, 0.0)];
        let (_, Some(own), _) = first(&s, false) else { panic!("a column") };
        s.lines = vec![(0.0, 210.0 - own - 3.0)];
        let (placed, at, _) = first(&s, true);
        assert!(placed && at.is_some_and(|x| (x - (own + 3.0)).abs() < 1e-6), "{at:?} for {}", own + 3.0);
    }

    /// [`Val::take`] and [`Val::into_list`] hand over the value they find without copying it.
    #[test]
    fn taking_a_value_keeps_its_storage() {
        let mut v = read(b"/1 [ (a story) << /0 (its frame) >> ] /2 (defaults)").unwrap();
        let (Some(Val::List(l)), Some(Val::Str(s))) = (v.get("1"), v.get("2")) else { panic!("a list and a string") };
        let (list, string) = (l.as_ptr(), s.as_ptr());
        let taken = v.take("1").unwrap().into_list();
        assert_eq!(taken.as_ptr(), list);
        assert_eq!(taken.len(), 2);
        let Some(Val::Str(s)) = v.take("2") else { panic!("a string") };
        assert_eq!(s.as_ptr(), string);
        assert_eq!(v, Val::Dict(BTreeMap::new()));
        assert_eq!(v.take("1"), None);
        assert_eq!(Val::Num(1.0).take("1"), None);
        assert_eq!(Val::Str("x".into()).into_list(), Vec::new());
    }

    /// [`Texts::read`] gives the same stories, defaults, frames, styles, Kinsoku sets and fonts as
    /// copying each of them out of the parsed document does, and reads nothing where that finds
    /// nothing.
    #[test]
    fn the_text_document_reads_the_same_as_copying_its_parts() {
        type Parts = (Vec<Val>, Val, Val, Vec<Val>, Vec<Val>, Vec<Val>, Vec<Option<Kinsoku>>, Vec<(String, Option<String>)>);
        let copied = |document: &str| -> Option<Parts> {
            let doc = names::numbered(read(document.as_bytes())?);
            let fonts = doc.get("0")?.get("1")?.get("0")?.list();
            let fonts = fonts
                .iter()
                .map(|f| {
                    let record = f.get("0").and_then(|f| f.get("0"));
                    let text = |k: &str| record.and_then(|r| r.get(k)).and_then(Val::str);
                    (text("0").unwrap_or_default().to_string(), text("5").and_then(record_version).map(str::to_string))
                })
                .collect();
            let main = doc.get("1")?;
            let sheets = |key: &str| -> Vec<Val> {
                let list = doc.get("0").and_then(|d| d.get(key)).and_then(|s| s.get("0")).map(Val::list).unwrap_or_default();
                list.iter().take(MAX_SHEETS).map(|s| s.get("0").cloned().unwrap_or(Val::Dict(BTreeMap::new()))).collect()
            };
            Some((
                main.get("1")?.list().to_vec(),
                main.get("2")?.clone(),
                main.get("3").cloned().unwrap_or(Val::Dict(BTreeMap::new())),
                doc.get("0")?.get("8")?.get("0")?.list().to_vec(),
                sheets("5"),
                sheets("6"),
                kinsoku_sets(&doc),
                fonts,
            ))
        };
        let read_parts = |document: &str| -> Option<Parts> {
            // Padded so that the data's end, `~>`, stays on one line.
            let mut document = document.to_string();
            while crate::import::tests_native::native_with_text("", &document).contains("\n%>\n") {
                document.push('\n');
            }
            let t = Texts::read(crate::import::tests_native::native_with_text("", &document).as_bytes())?;
            let fonts = t.fonts.iter().map(|f| (f.name.clone(), f.version.clone())).collect();
            Some((t.stories, t.defaults, t.para_defaults, t.frames, t.char_sheets, t.para_sheets, t.kinsoku_sets, fonts))
        };
        let plain = crate::import::tests_native::text_document(&[
            ("First story", 0, (10.0, 20.0), (1.0, 2.0), 0.0),
            ("Second, longer story", 2, (30.0, 40.0), (3.0, 4.0), 5.0),
            ("Third", 1, (50.0, 60.0), (5.0, 6.0), 0.0),
        ]);
        let full = plain
            .replacen(
                "/8 << /0 [",
                "/4 << /0 [ << /0 << /0 (PhotoshopKinsokuHard) >> >> << /0 << /0 (Own) >> >> ] >> \
                 /5 << /0 [ << /0 << /0 (Normal) /6 << /1 9.0 >> >> >> << /1 0 >> ] >> \
                 /6 << /0 [ << /0 << /0 (Body) /5 << /0 2 >> >> >> ] >> /8 << /0 [",
                1,
            )
            .replacen("/2 << /1 12.0 >>", "/2 << /1 12.0 /0 1 >> /3 << /0 2 /33 1 >>", 1);
        let cases = [
            ("every part", full.clone(), true),
            ("no paragraph defaults", plain.clone(), true),
            ("stories that aren't a list", full.replacen("\n/1 << /1 [", "\n/1 << /1 5 /7 [", 1), true),
            ("frames that aren't a list", full.replacen("/8 << /0 [", "/8 << /0 5 /7 [", 1), true),
            ("no defaults", full.replacen("/2 << /1 12.0 /0 1 >>", "", 1), false),
            ("no frames", full.replacen("/8 << /0 [", "/9 << /0 [", 1), false),
            ("no stories", full.replacen("\n/1 << /1 [", "\n/1 << /7 [", 1), false),
            ("no fonts", full.replacen("/0 << /1 << /0 [", "/0 << /1 << /7 [", 1), false),
        ];
        for (case, document, reads) in cases {
            assert!(case == "every part" || document != full, "{case} changes the document");
            let want = copied(&document);
            assert_eq!(want.is_some(), reads, "{case}");
            assert_eq!(read_parts(&document), want, "{case}");
        }
        let Some((stories, defaults, para_defaults, frames, char_sheets, para_sheets, kinsoku, fonts)) = read_parts(&full) else { panic!("read") };
        assert_eq!((stories.len(), frames.len(), char_sheets.len(), para_sheets.len(), fonts.len()), (3, 3, 2, 1, 1));
        assert_eq!(kinsoku, [Some(Kinsoku::Hard), None]);
        assert!(defaults.get("0").is_some() && para_defaults.get("33").is_some());
    }
}
