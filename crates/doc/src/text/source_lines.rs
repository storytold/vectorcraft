//! The lines the app that wrote a file laid its area type out in ([`SourceLines`]).

use super::{CharStyle, PathData, TextKind, TextObject, text_hash};
use serde::{Deserialize, Serialize};

/// Where the file this area type came from ends each of its lines, kept with the type because
/// laying the text out again can't be sure to find the same breaks: the other app composes and
/// hyphenates by rules of its own, and the fonts a file carries have no kerning. Layout breaks the
/// lines here while what decides them is as the file had it ([`TextObject::source_lines_in_use`])
/// and they still fit the room there is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLines {
    /// The byte of the plain text each line ends before, in order. A line's trailing spaces and a
    /// forced line break are its own; so is the `\n` that ends its paragraph.
    pub ends: Vec<usize>,
    /// Those of [`Self::ends`] that split a word with a hyphen, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hyphens: Vec<usize>,
    /// The file gives none of the type's paragraphs a composer, so its breaks tell which one it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub composer_unset: bool,
    /// What decides the breaks, as the file had it ([`TextObject::line_break_inputs`]).
    pub inputs: u64,
}

impl SourceLines {
    /// The lines of the plain text's bytes `from..to` (a paragraph without its `\n`): where each
    /// ends and whether a hyphen ends it. None when no line ends inside it.
    pub fn within(&self, from: usize, to: usize) -> Option<impl Iterator<Item = (usize, bool)> + '_> {
        let start = self.ends.partition_point(|&end| end <= from);
        let ends = self.ends.get(start..)?;
        ends.first().filter(|&&end| end < to)?;
        let mut past = false;
        let ends = ends.iter().take_while(move |&&end| !std::mem::replace(&mut past, end >= to));
        Some(ends.map(move |&end| (end.min(to), self.hyphens.binary_search(&end).is_ok())))
    }

    /// Are the plain text's bytes `from..to` (a paragraph without its `\n`) one line of the file's?
    pub fn one_line(&self, from: usize, to: usize) -> bool {
        let at = self.ends.partition_point(|&end| end <= from);
        let starts = from == 0 || at.checked_sub(1).and_then(|k| self.ends.get(k)) == Some(&from);
        starts && self.ends.get(at).is_some_and(|&end| end == to || end == to + 1)
    }
}

/// `style` without what only paints its characters or names it: what is left decides their widths
/// and where a line may break.
pub(super) fn setting(style: &CharStyle) -> CharStyle {
    let plain = CharStyle::default();
    CharStyle {
        fill: plain.fill,
        fill_plate_source: plain.fill_plate_source,
        fill_source_inks: plain.fill_source_inks,
        fill_opacity: plain.fill_opacity,
        stroke: plain.stroke,
        stroke_opacity: plain.stroke_opacity,
        stroke_plate_source: plain.stroke_plate_source,
        stroke_source_inks: plain.stroke_source_inks,
        outlines_darken: plain.outlines_darken,
        stroke_width: plain.stroke_width,
        stroke_cap: plain.stroke_cap,
        stroke_join: plain.stroke_join,
        stroke_miter_limit: plain.stroke_miter_limit,
        stroke_dash: plain.stroke_dash,
        stroke_align: plain.stroke_align,
        overprint_fill: plain.overprint_fill,
        overprint_stroke: plain.overprint_stroke,
        underline: plain.underline,
        strikethrough: plain.strikethrough,
        style_name: plain.style_name,
        ..style.clone()
    }
}

/// The widths the frame `path` gives lines, wherever it lies: a box by its width alone, so that
/// making it taller or shorter only shows more or fewer of its lines, and another shape by its
/// outline.
fn frame_shape(path: &PathData) -> String {
    // A thousandth of a point: moving a frame rounds its points.
    let near = |v: f64| (v * 1000.0).round();
    let Some(bounds) = path.bounds() else { return String::new() };
    let outline = path.to_bezpath();
    // Every point is one of the box's corners, all four are there, and each side runs along it.
    let corner = |p: kurbo::Point| {
        let on = |a: f64, b: f64| (a - b).abs() < 1e-3;
        let side = |v: f64, low: f64, high: f64| if on(v, low) { Some(0) } else { on(v, high).then_some(1) };
        Some((side(p.x, bounds.x0, bounds.x1)?, side(p.y, bounds.y0, bounds.y1)?))
    };
    let one_side = |points: &[(i32, i32)]| points.windows(2).all(|p| p[0].0 == p[1].0) || points.windows(2).all(|p| p[0].1 == p[1].1);
    let mut corners = vec![];
    let along_sides = outline.elements().iter().all(|el| {
        // A segment starts where the one before it ended. A curve whose points turn a corner bends.
        let start = corners.len().saturating_sub(1);
        let points: &[kurbo::Point] = match el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => &[*p],
            kurbo::PathEl::QuadTo(a, p) => &[*a, *p],
            kurbo::PathEl::CurveTo(a, b, p) => &[*a, *b, *p],
            kurbo::PathEl::ClosePath => &[],
        };
        points.iter().all(|&p| corner(p).map(|c| corners.push(c)).is_some()) && corners.get(start..).is_none_or(one_side)
    });
    let is_box = path.subpaths.len() == 1
        && along_sides
        && [(0, 0), (0, 1), (1, 0), (1, 1)].iter().all(|c| corners.contains(c))
        // The frame closes with a straight line from its last point to its first.
        && corners.first().zip(corners.last()).is_some_and(|(&first, &last)| one_side(&[last, first]));
    if is_box {
        return format!("box {}", near(bounds.width()));
    }
    let at = |p: kurbo::Point| format!("{} {} ", near(p.x - bounds.x0), near(p.y - bounds.y0));
    outline
        .elements()
        .iter()
        .map(|el| match *el {
            kurbo::PathEl::MoveTo(p) => format!("M{}", at(p)),
            kurbo::PathEl::LineTo(p) => format!("L{}", at(p)),
            kurbo::PathEl::QuadTo(a, p) => format!("Q{}{}", at(a), at(p)),
            kurbo::PathEl::CurveTo(a, b, p) => format!("C{}{}{}", at(a), at(b), at(p)),
            kurbo::PathEl::ClosePath => "Z".to_string(),
        })
        .collect()
}

impl TextObject {
    /// A hash of what decides where this horizontal area type breaks its lines: its text, how its
    /// characters and paragraphs are set, and the widths its frame gives them. Not the objects it
    /// wraps round, which layout checks the lines against. None for other type.
    pub fn line_break_inputs(&self) -> Option<u64> {
        let TextKind::Area { frame } = &self.kind else { return None };
        if self.vertical {
            return None;
        }
        let mut parts = vec![frame_shape(frame)];
        // A change of paint splits a run in two that are still set as one.
        let (mut at, mut last) = (0, String::new());
        for run in self.runs.iter().filter(|r| !r.text.is_empty()) {
            let style = serde_json::to_string(&setting(&run.style)).ok()?;
            if style != last {
                parts.push(format!("{at}{style}"));
                last = style;
            }
            if let Some(graphic) = &run.inline {
                parts.push(format!("{at}{}", serde_json::to_string(graphic).ok()?));
            }
            parts.push(run.text.clone());
            at += run.text.len();
        }
        for para in 0..=self.runs.iter().map(|r| r.text.matches('\n').count()).sum::<usize>() {
            let mut para = self.para_at(para).clone();
            para.style_name = None;
            parts.push(serde_json::to_string(&para).ok()?);
        }
        let area = &self.area;
        let cells = (area.rows, area.columns, area.gutter, area.row_gutter, area.inset, area.flow, area.fit);
        let setting = (self.optical_margin, self.system_layout, self.fractional_widths, self.dynamic_text);
        parts.push(serde_json::to_string(&(cells, setting)).ok()?);
        Some(text_hash(parts.iter().map(String::as_str)))
    }

    /// Is this area type in a frame that isn't an upright box, so that its lines differ in width?
    pub fn in_shaped_frame(&self) -> bool {
        matches!(&self.kind, TextKind::Area { frame } if !frame_shape(frame).starts_with("box "))
    }

    /// Keep the lines the type's file laid it out in: `ends` and `hyphens` as [`SourceLines`] has
    /// them, for the type as it is now. Nothing is kept for type that isn't horizontal area type.
    pub fn keep_source_lines(&mut self, ends: Vec<usize>, hyphens: Vec<usize>) {
        self.source_lines = self.line_break_inputs().map(|inputs| Box::new(SourceLines { ends, hyphens, composer_unset: false, inputs }));
    }

    /// Give area type the frame `frame`, and return the one it had. The lines its file laid it out
    /// in stay in use if they were: the frame is the file's own, or made to show the file's lines.
    /// None, and nothing changes, for other type.
    pub fn reframe(&mut self, frame: PathData) -> Option<PathData> {
        let in_use = self.source_lines_in_use().is_some();
        let TextKind::Area { frame: old } = &mut self.kind else { return None };
        let old = std::mem::replace(old, frame);
        if in_use {
            self.renew_source_lines();
        }
        Some(old)
    }

    /// Take the type as it is now for the type of its file, whose lines it had in use before a change
    /// that keeps the lines (its frame, or its size with the frame's).
    pub(super) fn renew_source_lines(&mut self) {
        if let Some(inputs) = self.line_break_inputs() {
            self.source_lines.iter_mut().for_each(|lines| lines.inputs = inputs);
        }
    }

    /// The lines the file this type came from laid it out in, while what decides them is still as
    /// the file had it; none once that was edited, and for other type.
    pub fn source_lines_in_use(&self) -> Option<&SourceLines> {
        let lines = self.source_lines.as_deref()?;
        (self.line_break_inputs() == Some(lines.inputs)).then_some(lines)
    }
}
