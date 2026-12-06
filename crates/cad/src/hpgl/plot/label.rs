//! Labels (LB, and BL with PB): each line of a label's text is placed where the plotter would
//! letter it, as the character size (SI, SR), direction (DI, DR), slant (SL), label origin (LO)
//! and extra spacing (ES) set it, and the pen moves past it.
//!
//! The characters are spaced at a fixed pitch: a character cell is 1.5 times the character width
//! across and twice the character height up. ES adds a share of a cell between characters and
//! lines. In a label, CR returns to the start of the line, LF moves down a line and BS back a
//! character; other control characters are left out. VectorCraft's own rules where the device
//! decides: the type is the document's default typeface, its capitals as tall as the character
//! height and each line stretched to run its characters' cells; with LO 1 or 11 the pen ends where
//! the next character would go, with any other origin it returns to where the label started; and
//! only printable ASCII is read, any other character becoming U+FFFD with a warning.

use kurbo::{Affine, Point, Rect, Vec2};

use super::{FAR_AWAY, LIMIT, MAX_SHAPES, Plot, TOO_MANY};
use crate::hpgl::PT_PER_PLU;

/// Plotter units per centimeter.
const PLU_PER_CM: f64 = 400.0;
/// The character width and height after DF, in centimeters.
const DEFAULT_SIZE: (f64, f64) = (0.187, 0.269);
/// The character width and height of SR with no parameters, in percent of P2 - P1.
const DEFAULT_RELATIVE: (f64, f64) = (0.75, 1.5);
/// The most bytes of label text an import reads.
const MAX_TEXT: usize = if cfg!(test) { 1 << 12 } else { 1 << 20 };
/// The most label lines an import makes: each is laid out in a font.
const MAX_LINES: usize = if cfg!(test) { 64 } else { 1 << 16 };

pub(in crate::hpgl) const NOT_ASCII: &str = "characters in labels other than printable ASCII were read as U+FFFD";
pub(in crate::hpgl) const TOO_MUCH_TEXT: &str = "the file has more than 1 MB of label text: the rest is left out";
pub(in crate::hpgl) const TOO_MANY_LINES: &str = "the file has more than 65,536 lines of labels: the rest are left out";

/// A character size in force.
#[derive(Clone, Copy, Debug)]
enum Size {
    /// SI: width and height in centimeters.
    Absolute(f64, f64),
    /// SR: width and height in percent of P2 - P1 across and up.
    Relative(f64, f64),
}

/// A label direction in force.
#[derive(Clone, Copy, Debug)]
enum Direction {
    /// DI: run and rise.
    Absolute(Vec2),
    /// DR: run and rise in percent of P2 - P1 across and up.
    Relative(Vec2),
}

/// One line of a label: printable characters in a row.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::hpgl) struct LabelLine {
    /// Text space (points, y down, the first character's baseline start at the origin) to where
    /// the art lies (plotter units, y up).
    pub xf: Affine,
    pub text: String,
    /// The character height, in points.
    pub height: f64,
    /// From the left of the first character to the right of the last, in points.
    pub width: f64,
    pub color: [u8; 3],
}

/// The lettering attributes, the label buffer and the label budget.
#[derive(Clone, Debug)]
pub(super) struct Lettering {
    size: Size,
    direction: Direction,
    slant: f64,
    origin: u8,
    extra: (f64, f64),
    /// BL's label, for PB.
    buffer: Vec<u8>,
    /// Where the last label left the pen, and the start of the line it ended on.
    after: Option<(Point, Point)>,
    /// Bytes of label text read so far.
    bytes: usize,
    /// Label lines made so far.
    pub lines: usize,
}

impl Default for Lettering {
    fn default() -> Self {
        let mut l = Self {
            size: Size::Absolute(0.0, 0.0),
            direction: Direction::Absolute(Vec2::new(1.0, 0.0)),
            slant: 0.0,
            origin: 1,
            extra: (0.0, 0.0),
            buffer: vec![],
            after: None,
            bytes: 0,
            lines: 0,
        };
        l.defaults();
        l
    }
}

impl Lettering {
    /// DF: the size, direction, slant, origin and spacing as they start.
    pub fn defaults(&mut self) {
        self.size = Size::Absolute(DEFAULT_SIZE.0, DEFAULT_SIZE.1);
        self.direction = Direction::Absolute(Vec2::new(1.0, 0.0));
        (self.slant, self.origin, self.extra) = (0.0, 1, (0.0, 0.0));
    }

    /// SI, SR, DI, DR, SL, LO or ES with its parameters `v`.
    pub fn set(&mut self, op: [u8; 2], v: &[f64]) {
        let pair = |default: (f64, f64)| match v {
            [a, b, ..] => (*a, *b),
            _ => default,
        };
        match &op {
            b"SI" => {
                let (w, h) = pair(DEFAULT_SIZE);
                self.size = Size::Absolute(w, h);
            }
            b"SR" => {
                let (w, h) = pair(DEFAULT_RELATIVE);
                self.size = Size::Relative(w, h);
            }
            b"DI" | b"DR" => {
                let (run, rise) = pair((1.0, 0.0));
                let d = Vec2::new(run, rise);
                self.direction = if op[1] == b'I' { Direction::Absolute(d) } else { Direction::Relative(d) };
            }
            b"SL" => self.slant = v.first().copied().unwrap_or(0.0),
            b"LO" => {
                let n = v.first().map_or(1.0, |n| n.round());
                self.origin = if matches!(n as i64, 1..=9 | 11..=19) { n as u8 } else { 1 };
            }
            b"ES" => self.extra = (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0)),
            _ => {}
        }
    }

    /// BL: keep `text` for PB.
    pub fn buffer(&mut self, text: Vec<u8>) {
        self.buffer = text;
    }
}

impl Plot<'_> {
    /// The bytes of a label read from `start` to `end`, its terminator left out, within the
    /// budget for label text.
    pub(super) fn label_text(&mut self, start: usize, end: usize) -> Vec<u8> {
        let mut text = self.src.get(start..end).unwrap_or_default();
        if let Some((&last, rest)) = text.split_last()
            && last == self.terminator
        {
            text = rest;
        }
        self.within_budget(text)
    }

    /// PB: the label BL kept, charged again each time it is printed.
    pub(super) fn buffered_text(&mut self) -> Vec<u8> {
        let kept = std::mem::take(&mut self.lettering.buffer);
        let text = self.within_budget(&kept);
        self.lettering.buffer = kept;
        text
    }

    fn within_budget(&mut self, mut text: &[u8]) -> Vec<u8> {
        let left = MAX_TEXT.saturating_sub(self.lettering.bytes);
        if text.len() > left {
            self.warn(TOO_MUCH_TEXT);
            text = &text[..left];
        }
        self.lettering.bytes += text.len();
        text.to_vec()
    }

    /// The character width and height in plotter units.
    fn char_size(&self) -> (f64, f64) {
        match self.lettering.size {
            Size::Absolute(w, h) => (w * PLU_PER_CM, h * PLU_PER_CM),
            Size::Relative(w, h) => (w / 100.0 * (self.p2.x - self.p1.x), h / 100.0 * (self.p2.y - self.p1.y)),
        }
    }

    /// The unit vector along which characters follow, in plotter units before rotation.
    fn label_direction(&self) -> Vec2 {
        let d = match self.lettering.direction {
            Direction::Absolute(d) => d,
            Direction::Relative(d) => Vec2::new(d.x / 100.0 * (self.p2.x - self.p1.x), d.y / 100.0 * (self.p2.y - self.p1.y)),
        };
        let len = d.hypot();
        if len > 0.0 && len.is_finite() { d / len } else { Vec2::new(1.0, 0.0) }
    }

    /// LB: `text` lettered from the pen.
    pub(super) fn label(&mut self, text: Vec<u8>) {
        self.flush();
        let (w, h) = self.char_size();
        let (w, h) = (w.abs(), h.abs());
        let across = self.label_direction();
        let up = Vec2::new(-across.y, across.x);
        let (extra_chars, extra_lines) = self.lettering.extra;
        let advance = across * (1.5 * w * (1.0 + extra_chars).max(0.0));
        let line = up * (2.0 * h * (1.0 + extra_lines).max(0.0));
        let start = self.pos;
        let mut line_start = match self.lettering.after {
            Some((end, line_start)) if end == start => line_start,
            _ => start,
        };
        let mut at = start;
        let mut runs: Vec<(Point, String)> = vec![];
        let mut run: Option<(Point, String)> = None;
        for &c in &text {
            let printed = match c {
                0x20..=0x7e => char::from(c),
                0x80.. => {
                    self.warn(NOT_ASCII);
                    char::REPLACEMENT_CHARACTER
                }
                b'\r' | b'\n' | 0x08 => {
                    runs.extend(run.take());
                    match c {
                        b'\r' => at = line_start,
                        b'\n' => {
                            at -= line;
                            line_start -= line;
                        }
                        _ => at -= advance,
                    }
                    continue;
                }
                _ => continue,
            };
            run.get_or_insert_with(|| (at, String::new())).1.push(printed);
            at += advance;
        }
        runs.extend(run.take());
        let origin = self.lettering.origin;
        // 1 to 3 at the left, 4 to 6 centered, 7 to 9 at the right; bottom, middle, top in each.
        let (along, rise) = (f64::from((origin % 10 - 1) / 3) / 2.0, f64::from((origin % 10 - 1) % 3) / 2.0);
        let offset = if origin > 10 { across * (0.5 * w * (2.0 * along - 1.0)) + up * (0.5 * h * (2.0 * rise - 1.0)) } else { Vec2::ZERO };
        let color = self.stroke().map(|s| s.color);
        let mut lines = vec![];
        for (from, text) in runs {
            let Some(color) = color.filter(|_| h > 0.0 && text.chars().any(|c| c != ' ')) else { continue };
            let chars = text.chars().count() as f64;
            let width = (advance.hypot() * (chars - 1.0) + w).max(0.0);
            let base = from - across * (width * along) - up * (h * rise) + offset;
            let (k, t) = (1.0 / PT_PER_PLU, self.lettering.slant);
            let xf = Affine::new([across.x * k, across.y * k, -(up.x + across.x * t) * k, -(up.y + across.y * t) * k, base.x, base.y]);
            let (height, width) = (h * PT_PER_PLU, width * PT_PER_PLU);
            let b = (self.rot * xf).transform_rect_bbox(Rect::new(0.0, -height, width, 0.0));
            if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= LIMIT) {
                self.warn(FAR_AWAY);
                continue;
            }
            if self.lettering.lines >= MAX_LINES {
                self.warn(TOO_MANY_LINES);
                break;
            }
            if self.shapes.len() + self.lettering.lines >= MAX_SHAPES {
                self.warn(TOO_MANY);
                self.full = true;
                break;
            }
            self.lettering.lines += 1;
            lines.push(LabelLine { xf: self.rot * xf, text, height, width, color });
        }
        if !lines.is_empty() {
            self.labels.push((self.shapes.len(), lines));
        }
        let end = if origin % 10 == 1 { at } else { start };
        if end.x.is_finite() && end.y.is_finite() {
            self.pos = end;
        }
        self.lettering.after = Some((self.pos, if origin % 10 == 1 { line_start } else { start }));
    }
}
