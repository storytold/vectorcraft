//! Print Ink Fixes (`addon.color.printFixes`, Object › Plug-ins › Color Effects › Print Ink
//! Fixes…): a CMYK document's inks made ready for print in one undo step. Colours with more total
//! ink than the limit are scaled down to it, paper white fills and strokes stop overprinting, and black
//! ones start to, as Edit › Edit Colors › Overprint Black sets it.

use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::ColorMode;
use vectorcraft_doc::overprint::OverprintBlack;

use super::super::super::colorcmds::{Recolor, Scope, keeping_series_paint};
use super::super::super::overprint::{edit_counted, keeping_graph_overprint};
use super::super::super::{bad, checked_ids_or_selection, text_param};
use crate::{Result, Session};

use vectorcraft_addons::color::print_fixes::{C, Fixes};

pub(super) fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let fixes = Fixes::of(p)?;
    let st = s.doc()?;
    if st.doc.color_mode != ColorMode::Cmyk {
        return Err(bad(C, "Print Ink Fixes works on CMYK documents: choose File › Document Color Mode › CMYK Color first"));
    }
    let layers = st.doc.layers.iter().map(|l| l.id).collect();
    let roots = checked_ids_or_selection(s, p, C)?;
    // As Artwork Cleanup's: the selection, or the document while nothing is selected.
    let ids = match text_param(p, "scope", C)? {
        Some("document") => layers,
        None if roots.is_empty() => layers,
        Some("selection") if roots.is_empty() => return Err(bad(C, "nothing selected")),
        Some("selection") | None => roots,
        Some(other) => return Err(bad(C, format!("`scope` must be \"selection\" or \"document\", not {other:?}"))),
    };
    let black = OverprintBlack { min_k: fixes.overprint_black, fill: fixes.fill, stroke: fixes.stroke, ..OverprintBlack::default() };
    let (mut ink, mut white, mut blacks) = (0, 0, 0);
    let changed = edit_counted(s, "Print Ink Fixes", |d| {
        if fixes.ink_limit > 0.0 {
            let spots = d.spot_names();
            // Spot inks and Registration aren't process ink: they keep their colour and link.
            let links = |c: &mut Color, link: &mut Option<String>, _: &mut f32| {
                if link.as_ref().is_some_and(|n| n == REGISTRATION || spots.contains(n)) {
                    return false;
                }
                let new = fixes.limit(*c);
                if new == *c {
                    return false;
                }
                (*c, *link) = (new, None);
                true
            };
            let scope = Scope { fill: fixes.fill, stroke: fixes.stroke, images: false, patterns: false };
            ink = keeping_series_paint(d, &ids, |d| Recolor::with_links(scope, &|c| fixes.limit(c), &links).run(d, &ids))?;
        }
        if !fixes.remove_white_overprint && fixes.overprint_black <= 0.0 {
            return Ok(ink);
        }
        let (spots, inks) = (d.spot_names(), d.spot_ink_names());
        let overprinted = keeping_graph_overprint(d, &ids, |d| {
            for id in &ids {
                if let Some(n) = d.node_mut(*id) {
                    let (w, b) = fixes.overprint(n, &black, &spots, &inks);
                    (white, blacks) = (white + w, blacks + b);
                }
            }
            white + blacks
        });
        Ok(ink + overprinted)
    })?;
    Ok(json!({ "changed": changed, "inkLimited": ink, "whiteOverprintRemoved": white, "blackOverprinted": blacks }))
}
