//! The color changes of the print fixes.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_color::Color;
use vectorcraft_doc::overprint::{OverprintBlack, is_paper_white};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::{bad, number_or, switch_or};

/// The command.
pub const C: &str = "addon.color.printFixes";

/// What `p` asks for.
pub struct Fixes {
    /// Most total ink, 0..4 (0: off).
    pub ink_limit: f32,
    exclude_pure_black: bool,
    pub remove_white_overprint: bool,
    /// Overprint Black's least black, 0..1 (0: off).
    pub overprint_black: f32,
    text_only: bool,
    pub fill: bool,
    pub stroke: bool,
}

/// The percentage `p` gives for `key` in 0..=`max`, as a fraction (0 when left out).
fn percent(p: &Value, key: &str, max: f64) -> Result<f32> {
    let v = number_or(p, key, 0.0, C)?;
    if !(0.0..=max).contains(&v) {
        return Err(bad(C, format!("`{key}` must be 0..{max}")));
    }
    Ok((v / 100.0) as f32)
}

impl Fixes {
    /// The fixes `p` asks for, each checked.
    pub fn of(p: &Value) -> Result<Self> {
        let f = Fixes {
            ink_limit: percent(p, "inkLimit", 400.0)?,
            exclude_pure_black: switch_or(p, "excludePureBlack", true, C)?,
            remove_white_overprint: switch_or(p, "removeWhiteOverprint", false, C)?,
            overprint_black: percent(p, "overprintBlack", 100.0)?,
            text_only: switch_or(p, "textOnly", false, C)?,
            fill: switch_or(p, "fill", true, C)?,
            stroke: switch_or(p, "stroke", true, C)?,
        };
        if f.ink_limit <= 0.0 && f.overprint_black <= 0.0 && !f.remove_white_overprint {
            return Err(bad(C, "give `inkLimit`, `removeWhiteOverprint` or `overprintBlack`"));
        }
        Ok(f)
    }

    /// `c` with its total ink scaled down to the limit: CMYK, and grey (black ink) unless
    /// pure blacks are excluded, which CMYK with black ink only is too.
    pub fn limit(&self, c: Color) -> Color {
        const E: f32 = 0.005;
        let max = self.ink_limit;
        match c {
            Color::Cmyk { c: cy, m, y, k } => {
                let total = cy + m + y + k;
                let pure_black = cy <= E && m <= E && y <= E;
                if total <= max || (self.exclude_pure_black && pure_black) || !total.is_finite() {
                    return c;
                }
                let s = max / total;
                Color::cmyk(cy * s, m * s, y * s, k * s)
            }
            Color::Gray { k } if k > max && !self.exclude_pure_black => Color::gray(max),
            _ => c,
        }
    }

    /// Remove white overprint from `n`'s own fills and strokes and its characters': true when
    /// that changed anything. A white linked to one of the spot inks `inks` is an ink and keeps
    /// overprinting ([`is_paper_white`]).
    fn unset_white(&self, n: &mut Node, inks: &BTreeSet<String>) -> bool {
        let mut changed = false;
        let mut off = |aimed: bool, white: bool, flag: &mut bool| {
            if aimed && white && *flag {
                *flag = false;
                changed = true;
            }
        };
        for it in &mut n.appearance.items {
            let aimed = if it.is_fill() { self.fill } else { self.stroke };
            let white = is_paper_white(it.paint(), inks);
            off(aimed, white, it.overprint_mut());
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                off(self.fill, is_paper_white(&r.style.fill, inks), &mut r.style.overprint_fill);
                off(self.stroke, is_paper_white(&r.style.stroke, inks), &mut r.style.overprint_stroke);
            }
        }
        // A colorized image's color is its fill.
        if n.colorize_overprints() {
            let white = n.extras().colorize.as_deref().is_some_and(|p| is_paper_white(p, inks));
            off(self.fill, white, &mut n.extras_mut().colorize_overprint);
        }
        changed
    }

    /// The overprint fixes on `n` and everything inside it: (objects whose white overprint was
    /// removed, objects set to overprint black). `spots`: the document's spot swatch names; `inks`:
    /// those that linked colors print as ([`vectorcraft_doc::Document::spot_ink_names`]).
    pub fn overprint(&self, n: &mut Node, black: &OverprintBlack, spots: &[String], inks: &BTreeSet<String>) -> (usize, usize) {
        let white = usize::from(self.remove_white_overprint && self.unset_white(n, inks));
        let blacks = self.overprint_black > 0.0 && (!self.text_only || matches!(n.kind, NodeKind::Text(_)));
        let mut counts = (white, usize::from(blacks && black.apply(n, spots)));
        for c in n.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
            let (w, b) = self.overprint(Arc::make_mut(c), black, spots, inks);
            counts = (counts.0 + w, counts.1 + b);
        }
        counts
    }
}
