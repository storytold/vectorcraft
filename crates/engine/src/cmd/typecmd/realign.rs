//! Changing the alignment of point type without moving its text (`text.setStyle {justify,
//! keepPosition}` and `addon.cleanup.alignInPlace`).

use std::ops::Range;

use craft_geom::{Affine, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Justify, TextKind, TextObject};
use vectorcraft_text::{FontDb, TextLayout, layout};

/// How much two lines' widths may differ and still count as equally long (text space).
const SAME_WIDTH: f64 = 1e-6;

/// The index of the longest nonempty line with a finite width in `span`; the last equally long one.
/// Strong negative tracking makes a line end before it starts: its length counts all the same.
fn longest_line(lay: &TextLayout, span: Range<usize>) -> Option<usize> {
    let lines = lay.lines.get(span.clone())?;
    let width = |l: &vectorcraft_text::LineInfo| (l.x1 - l.x0).abs();
    let eligible = |l: &vectorcraft_text::LineInfo| l.start < l.end && width(l).is_finite();
    let widest = lines.iter().filter(|l| eligible(l)).map(width).reduce(f64::max)?;
    lines.iter().rposition(|l| eligible(l) && width(l) >= widest - SAME_WIDTH).map(|i| span.start + i)
}

/// Layout displacement of a line's start in text space, including the writing direction.
/// Alignment preserves line breaks; a missing line or a mismatched byte range is skipped.
fn line_displacement(was: &TextLayout, now: &TextLayout, i: usize) -> Option<Vec2> {
    let (from, to) = (was.lines.get(i)?, now.lines.get(i)?);
    if (from.start, from.end) != (to.start, to.end) {
        return None;
    }
    let start = |x: f64| now.line_xf * craft_geom::Point::new(x, 0.0);
    let moved = start(to.x0) - start(from.x0);
    (moved.x.is_finite() && moved.y.is_finite() && moved != Vec2::ZERO).then_some(moved)
}

/// Shift each run's placed gradients and patterns by the layout displacement of its longest
/// line, taking the last equally long line. Runs without characters on a line, placed paint or
/// finite nonzero displacement keep their paints. Run byte ranges include inline graphics.
fn shift_char_paints(t: &mut TextObject, was: &TextLayout, now: &TextLayout) {
    let mut end = 0;
    for run in &mut t.runs {
        let start = end;
        end += run.text.len();
        let placed = |p: &Paint| match p {
            Paint::Gradient(g) => g.geom.is_some() || g.has_freeform_points(),
            Paint::Pattern { .. } => true,
            Paint::None | Paint::Solid { .. } => false,
        };
        if start == end || ![&run.style.fill, &run.style.stroke].into_iter().any(placed) {
            continue;
        }
        let first = was.lines.partition_point(|l| l.end <= start);
        let count = was.lines.iter().skip(first).take_while(|l| l.start < end).count();
        let Some(by) = longest_line(was, first..first + count).and_then(|i| line_displacement(was, now, i)) else { continue };
        let a = Affine::translate(by);
        for paint in [&mut run.style.fill, &mut run.style.stroke] {
            match paint {
                Paint::Gradient(g) => g.transform(a),
                Paint::Pattern { xf, .. } => *xf = a * *xf,
                Paint::None | Paint::Solid { .. } => {}
            }
        }
    }
}

/// Align paragraphs `span` of `t` (`None`: every one) as `justify` and move point type so that the
/// longest of all its lines stays where it is. Each run's placed gradients and patterns follow
/// the layout displacement of its own longest line, taking the last equally long line.
/// When the object's longest line is in a paragraph whose alignment stays, the object does not
/// move and the other paragraphs move about its anchor. Area type and type on a path only change
/// their alignment. The caller refreshes the cached bounds. Returns whether a paragraph's
/// alignment changed.
pub(crate) fn realign_in_place(t: &mut TextObject, span: Option<Range<usize>>, justify: Justify) -> bool {
    let mut aligned = t.clone();
    let mut changed = false;
    aligned.edit_paras(span, |para| {
        changed |= para.justify != justify;
        para.justify = justify;
    });
    if !changed {
        return false;
    }
    if matches!(t.kind, TextKind::Point) {
        let db = FontDb::global();
        let (was, now) = (layout(db, t), layout(db, &aligned));
        if let Some(moved) = longest_line(&was, 0..was.lines.len()).and_then(|i| line_displacement(&was, &now, i)) {
            aligned.xf *= Affine::translate(-moved);
        }
        shift_char_paints(&mut aligned, &was, &now);
    }
    *t = aligned;
    true
}

#[cfg(test)]
mod tests;
