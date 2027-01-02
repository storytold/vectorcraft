//! The layout caches of edited type: Auto Size, Dynamic Text's Block, and the bounds and baselines that
//! the document keeps for each text object.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, PathData};
use vectorcraft_doc::{Document, TextObject};

mod block;
pub use block::{SIZES as BLOCK_SIZES, fit_metrics as block_fit_metrics, needed_room};

/// What the engine's tests of Block read.
#[cfg(feature = "test-counts")]
#[doc(hidden)]
pub mod testing {
    pub use super::block::{BLOCK_PASSES, SIZES, size_at};
}

/// The runs of type `t` of `d` that its layout draws: those with a glyph outline (list markers and ruby
/// included) or an underline or strikethrough bar, laid out as the renderer lays it out.
pub fn drawn_runs(d: &Document, t: &TextObject) -> BTreeSet<usize> {
    let db = vectorcraft_text::FontDb::global();
    let resolved = d.inline_resolved(t);
    let lay = vectorcraft_text::layout(db, &resolved);
    let mut painted: BTreeSet<usize> = lay.glyphs.iter().chain(&lay.ruby).filter(|g| !g.outline.elements().is_empty()).map(|g| g.run).collect();
    painted.extend(vectorcraft_text::decorations(&lay, db, &resolved).into_iter().map(|(run, _)| run));
    painted
}

/// Recompute the layout caches (bounds and baselines) after a text edit. Every engine text edit ends here (typing
/// through `text.editRange` too), inside its `Session::edit`, so this is where Auto Size area type
/// ([`vectorcraft_doc::AreaFit::AutoHeight`]) fits its frame to the text, and Dynamic Text's Block
/// (`dynamic_text` on area type, `block_fit`) sizes each line to the frame: part of the
/// same undo step as the edit.
pub fn refresh_bounds(t: &mut TextObject) {
    refresh_bounds_with_layout(t);
}

/// Refresh a text object's caches and let callers reuse the layout that produced them. While the
/// Type tool edits, the tool and the next frame reuse it too ([`vectorcraft_text::shared_layout`]).
pub fn refresh_bounds_with_layout(t: &mut TextObject) -> Arc<vectorcraft_text::TextLayout> {
    // Edits that changed the paragraph count keep one paragraph style per paragraph.
    t.normalize_paras();
    block::block_fit(t);
    refresh_fitted(t)
}

/// The part of [`refresh_bounds_with_layout`] after Block has fitted the lines.
fn refresh_fitted(t: &mut TextObject) -> Arc<vectorcraft_text::TextLayout> {
    #[cfg(feature = "test-counts")]
    MEASURED.with_borrow_mut(|m| {
        if m.len() == 64 {
            m.remove(0);
        }
        m.push(t.plain_text());
    });
    auto_height(t);
    let stamp = vectorcraft_text::LayoutStamp::now();
    let (lay, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
    t.cached_bounds = Some(lay.bounds);
    t.cached_baselines = lay.baselines();
    t.cached_ink = Some((lay.bounds, ink));
    t.cache_fit(lay.fit_scale);
    let lay = Arc::new(lay);
    vectorcraft_text::share_layout(t, stamp, &lay);
    lay
}

/// [`refresh_bounds`] after a change that set the leading of the character at `at` to `leading`
/// (in text space; None: Auto): on area type with Block on the change goes to the frame's line gap
/// (`leading_to_line_gap`), and the lines are fitted again only when the gap changed.
pub fn refresh_with_leading(t: &mut TextObject, at: usize, leading: Option<f64>) {
    if block::leading_to_line_gap(t, at, leading) {
        refresh_fitted(t);
    } else {
        refresh_bounds(t);
    }
}

/// [`refresh_with_leading`] with the leading the character at `at` was just given (a character
/// style, Text Tweaker).
pub fn refresh_with_given_leading(t: &mut TextObject, at: usize) {
    if block::given_leading_to_line_gap(t, at) {
        refresh_fitted(t);
    } else {
        refresh_bounds(t);
    }
}

/// Move the leading the character at `at` was just given to the line gap of area type with Block on,
/// as [`refresh_with_given_leading`] does, for a caller that refreshes the type itself.
pub fn given_leading_to_line_gap(t: &mut TextObject, at: usize) {
    block::given_leading_to_line_gap(t, at);
}

/// [`refresh_bounds`] for a document that is opening: the first frame takes the layout
/// ([`vectorcraft_text::take_kept_layout`]) instead of laying the object out again.
pub fn refresh_bounds_for_first_frame(t: &mut TextObject) {
    t.normalize_paras();
    block::block_fit(t);
    auto_height(t);
    let stamp = vectorcraft_text::LayoutStamp::now();
    let (lay, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), t);
    t.cached_bounds = Some(lay.bounds);
    t.cached_baselines = lay.baselines();
    t.cached_ink = Some((lay.bounds, ink));
    t.cache_fit(lay.fit_scale);
    vectorcraft_text::keep_layout(t, stamp, lay);
}

/// The text-space bounds of area type's frame, when Auto Size can fit it: a rectangle (one
/// subpath, as large as its bounds) of horizontal type in one row, with some height.
pub fn auto_height_frame(t: &TextObject) -> Option<craft_geom::Rect> {
    use craft_geom::Shape;
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { return None };
    if t.area.fit != vectorcraft_doc::AreaFit::AutoHeight || t.vertical || t.area.rows > 1 || frame.subpaths.len() != 1 {
        return None;
    }
    let b = frame.bounds()?;
    // Measured at the origin: the products of coordinates far from it carry too much rounding.
    let area = frame.transformed(Affine::translate(-b.origin().to_vec2())).to_bezpath().area().abs();
    let finite = [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite());
    (finite && b.height() > 1e-6 && b.width() > 1e-6 && (area - b.area()).abs() <= b.area() * 1e-6).then_some(b)
}

#[cfg(feature = "test-counts")]
thread_local! {
    /// Tests: the text of each object [`refresh_bounds`] laid out on this thread, in order (the last 64).
    pub static MEASURED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
    /// Tests: how many times [`auto_height`] laid out text in its columns on this thread.
    pub static COLUMN_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: when set, [`auto_height`] lays out the columns at every step of its bisection on
    /// this thread.
    pub static FULL_SEARCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Auto Size: move the bottom of a rectangular area type frame to just below its last line (plus
/// the inset), so the frame's height follows the text. Text in several columns gets the least
/// height (to 0.01 pt) at which it fits. Type aligned other than to the top has no line shift in the
/// frame that fits it. True when the frame changed.
fn auto_height(t: &mut TextObject) -> bool {
    use craft_geom::Shape;
    let Some(b) = auto_height_frame(t) else { return false };
    let db = vectorcraft_text::FontDb::global();
    // Lay out in a frame as tall as the canvas allows: everything the width lets through flows.
    let tall = room_below(t.xf, b).min(1.0e5);
    if tall <= 1.0 {
        return false;
    }
    let mut probe = t.clone();
    let with_size = |probe: &mut TextObject, w: f64, h: f64| {
        if let vectorcraft_doc::TextKind::Area { frame } = &mut probe.kind {
            *frame = PathData::from_bezpath(&craft_geom::Rect::new(b.x0, b.y0, b.x0 + w, b.y0 + h).to_path(0.1));
        }
    };
    // Columns: all the text in one column as wide as each of them is surely tall enough.
    let cols = t.area.columns.max(1);
    let col_w = if cols > 1 { ((b.width() - t.area.gutter.max(0.0) * (cols - 1) as f64) / cols as f64).max(1.0) } else { b.width() };
    with_size(&mut probe, col_w, tall);
    probe.area.columns = 1;
    // Measured from the top: aligned in the tall probe the lines would sit far below. Their line shift
    // comes off once the frame fits them (`take_off_line_shift`).
    if probe.area.vertical_align != vectorcraft_doc::VerticalAlign::Top {
        (probe.area.vertical_align, probe.area.line_shift) = (vectorcraft_doc::VerticalAlign::Top, None);
    }
    let lay = vectorcraft_text::layout(db, &probe);
    let inset = t.area.inset.max(0.0);
    let Some(bottom) = lay.lines.iter().map(|l| l.baseline + l.descent).filter(|y| y.is_finite()).reduce(f64::max) else { return false };
    // The layout's fit test is `baseline + descent <= bottom + 0.01`: the last line fits exactly.
    let mut h = (bottom + inset - b.y0).clamp(1.0, tall);
    if cols > 1 {
        // The least height (to 0.01 pt) at which the columns hold the text.
        probe.area.columns = cols;
        let fits = |probe: &mut TextObject, h: f64| {
            #[cfg(feature = "test-counts")]
            COLUMN_LAYOUTS.with(|c| c.set(c.get() + 1));
            with_size(probe, b.width(), h);
            !vectorcraft_text::layout(db, probe).overflow
        };
        // The bisection runs on the one column's lines as `columns_hold` places them in the columns.
        // The columns are then laid out at the upper height it ends on and, when they hold the text
        // there, at the lower one, unless that is the 1 pt it starts from. When the one column
        // overflows, when text wraps around other objects, or when the columns don't hold the text
        // at the upper height or do hold it at the lower one, the columns are laid out at every step
        // of the bisection.
        let quick = !lay.overflow && t.wrap.is_empty();
        #[cfg(feature = "test-counts")]
        let quick = quick && !FULL_SEARCH.with(std::cell::Cell::get);
        let ends = quick.then(|| least_height(1.0, h, |x| columns_hold(&lay.lines, cols, b.y0, inset, x)));
        h = match ends {
            Some((lo, hi)) if fits(&mut probe, hi) && (lo <= 1.0 || !fits(&mut probe, lo)) => hi,
            _ => {
                if !fits(&mut probe, h) {
                    return false;
                }
                least_height(1.0, h, |x| fits(&mut probe, x)).1
            }
        };
    }
    if (h - b.height()).abs() <= 1e-6 {
        take_off_line_shift(t);
        return false;
    }
    // Scale the frame about its top edge, keeping its anchors (and their order) as they are.
    let a = Affine::translate((0.0, b.y0)) * Affine::scale_non_uniform(1.0, h / b.height()) * Affine::translate((0.0, -b.y0));
    let before = t.kind.clone();
    let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind else { return false };
    frame.transform(a);
    if !type_path_in_reach(t) {
        t.kind = before;
        return false;
    }
    take_off_line_shift(t);
    true
}

/// Takes the line shift off area type `t`, whose frame is as tall as its lines, when it counts
/// ([`vectorcraft_doc::AreaOptions::lines_lower`]) and the lines are aligned other than to the top:
/// they have no room to go lower or higher.
fn take_off_line_shift(t: &mut TextObject) {
    if t.area.vertical_align != vectorcraft_doc::VerticalAlign::Top && t.area.lines_lower() != (0.0, 0.0) {
        t.area.line_shift = None;
    }
}

/// How far down from its top, along its own axis, a frame with bounds `b` in the space of type
/// placed by `xf` can reach before a corner passes the active canvas's coordinate limit on the page
/// or the bottom passes the range text layout takes ([`type_path_in_reach`]).
fn room_below(xf: Affine, b: craft_geom::Rect) -> f64 {
    let limit = vectorcraft_doc::canvas::coord_limit();
    let [_, _, c, d, _, _] = xf.as_coeffs();
    let along = |at: f64, step: f64| if step == 0.0 { f64::INFINITY } else { (limit - at * step.signum()) / step.abs() };
    let corners = [b.x0, b.x1].map(|x| xf * craft_geom::Point::new(x, b.y0));
    corners.into_iter().map(|p| along(p.x, c).min(along(p.y, d))).fold(vectorcraft_doc::MAX_COORD_INFINITE - b.y0, f64::min)
}

/// Whether the frame of area type `t`, or the path of type on a path, is within the active canvas's
/// coordinate limit ([`vectorcraft_doc::canvas::coord_limit`]) on the page, and its points, in the
/// type's own space, within the range text layout takes: a frame or path past it would show no text.
pub fn type_path_in_reach(t: &TextObject) -> bool {
    use vectorcraft_doc::TextKind;
    let (TextKind::Area { frame: path } | TextKind::OnPath { path, .. }) = &t.kind else { return false };
    let limit = vectorcraft_doc::canvas::coord_limit();
    let near = |p: craft_geom::Point| p.x.abs().max(p.y.abs()) <= vectorcraft_doc::MAX_COORD_INFINITE;
    path.anchors().all(|(_, _, a)| near(a.p) && near(a.h_in) && near(a.h_out))
        && path.transformed(t.xf).bounds().is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= limit))
}

/// The bisection [`auto_height`] runs for text in columns, from `lo` (taken not to fit) and `hi`
/// (where it fits): at most 24 halvings, until they are at most 0.01 pt apart → (lo, hi).
fn least_height(mut lo: f64, mut hi: f64, mut fits: impl FnMut(f64) -> bool) -> (f64, f64) {
    for _ in 0..24 {
        if hi - lo <= 0.01 {
            break;
        }
        let mid = (lo + hi) * 0.5;
        if fits(mid) { hi = mid } else { lo = mid }
    }
    (lo, hi)
}

/// Do `cols` columns of a frame `h` tall (its top at `y0`, the text `inset` inside it) hold
/// `lines`, the text's lines laid out in one column as wide as each of them from the same top?
/// Each column takes the next lines while they end within its bottom, as layout tests them
/// (`baseline + descent <= bottom + 0.01`). A column's first line sits its
/// [`first_baseline`](vectorcraft_text::LineInfo::first_baseline) below `y0 + inset`, and the
/// lines after it keep their distances from it. A last line with no characters (after a return
/// that ends the text) may be left out, as layout leaves it out without overflowing. Layout
/// overflows without the one after a forced line break, which this counts as held.
fn columns_hold(lines: &[vectorcraft_text::LineInfo], cols: usize, y0: f64, inset: f64, h: f64) -> bool {
    let Some(first) = lines.first() else { return true };
    let bottom = y0 + h - inset + 0.01;
    let mut next = 0;
    for _ in 0..cols {
        let Some(start) = lines.get(next) else { break };
        let up = (start.baseline - start.first_baseline) - (first.baseline - first.first_baseline);
        next += lines.iter().skip(next).take_while(|l| l.baseline + l.descent - up <= bottom).count();
    }
    next >= lines.len() || (next + 1 == lines.len() && lines.last().is_some_and(|l| l.start == l.end))
}
