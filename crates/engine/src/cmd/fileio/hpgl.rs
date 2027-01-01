//! HP-GL for every path that writes plot files (`vectorcraft_cad::hpgl`): `document.export {format:
//! hpgl}` and Export As (one plot of an artboard, or one per artboard with Use Artboards), with the
//! options parsed from the params. Also the reader that opens them.

use craft_geom::Rect;
use serde_json::Value;
use vectorcraft_cad::hpgl::write::{DEFAULT_TOLERANCE, MANY_COLORS, MAX_PENS, TOLERANCE_RANGE};
use vectorcraft_cad::hpgl::{HpglOptions, HpglOutput, Origin, ReadError, Version};
use vectorcraft_doc::{Document, Node};

use super::super::{Result, bad, number_or, switch_or, text_param};
use super::reader::{Read, Reading, Source};
use super::{ArtboardPick, Encoded, FormatOption};
use crate::EngineError;
use crate::cmd::links::LinkBase;
use crate::cmd::place::document::measured_full;

const C: &str = "document.export";

/// Reads a plot file in order, one on disk through a window that moves along with it.
pub(super) fn read(file: Source<'_>, _: &Reading<'_>) -> Result<Read> {
    let i = vectorcraft_cad::hpgl::import_file(file).map_err(|e| match e {
        ReadError::Source(e) => e.into(),
        ReadError::Plot(why) => EngineError::Other(why),
    })?;
    Ok(Read::of(i.document, i.warnings))
}

/// The options `document.formats` lists for HP-GL.
pub(super) const OPTIONS: &[FormatOption] = &[
    super::ARTBOARD,
    super::ARTBOARDS,
    super::RANGE,
    super::USE_ARTBOARDS,
    FormatOption {
        name: "hpglVersion",
        ty: "string",
        default: "\"hpgl\"",
        description: "hpgl (IN, SP, PU and PD only; a coordinate outside -32,768 to 32,767 gets a warning) or hpgl2 (also the pens' colors, NP and PC, and each pen's paths as one encoded polyline, PE)",
    },
    FormatOption {
        name: "curveTolerance",
        ty: "number",
        default: "0.1",
        description: "how far the straight moves a curve becomes may lie from it, in points (0.01 to 10)",
    },
    FormatOption {
        name: "pens",
        ty: "array",
        default: "null",
        description: "the pen table, pen 1's color first: up to 255 \"#rrggbb\" colors, each path drawn with the pen of the nearest color; null: a pen for each color in the order the art first draws in it, numbered alike in every file of one export",
    },
    FormatOption {
        name: "origin",
        ty: "string",
        default: "\"bottomLeft\"",
        description: "bottomLeft or center: where (0, 0) lies on the artboard (or the art's bounds)",
    },
    FormatOption {
        name: "sortPaths",
        ty: "boolean",
        default: "false",
        description: "draw each pen's next path from the end nearest where the pen stopped, instead of in paint order",
    },
    FormatOption {
        name: "insideFirst",
        ty: "boolean",
        default: "false",
        description: "draw a path only after the pen's paths that lie inside it (a letter's counter before the letter, a hole before the part), the paths otherwise in paint order; with sortPaths, the nearest of the paths free to draw comes next",
    },
];

/// The HP-GL options in `p` (the region is set per plot).
fn parse(p: &Value) -> Result<HpglOptions> {
    let mut o = HpglOptions::default();
    if let Some(s) = text_param(p, "hpglVersion", C)? {
        let key = "hpglVersion";
        o.version = Version::from_id(s).ok_or_else(|| bad(C, format!("`{key}` must be one of {}", Version::ALL.map(Version::id).join(", "))))?;
    }
    let x = number_or(p, "curveTolerance", DEFAULT_TOLERANCE, C)?;
    if !TOLERANCE_RANGE.contains(&x) {
        let (key, min, max) = ("curveTolerance", TOLERANCE_RANGE.start(), TOLERANCE_RANGE.end());
        return Err(bad(C, format!("`{key}` must be between {min} and {max} (got {x})")));
    }
    o.tolerance = x;
    match p.get("pens") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let colors: Option<Vec<[u8; 3]>> = v.as_array().filter(|a| (1..=MAX_PENS).contains(&a.len())).and_then(|a| a.iter().map(hex).collect());
            o.pens = colors.ok_or_else(|| bad(C, "`pens` must be an array of 1 to 255 #rrggbb colors"))?;
        }
    }
    if let Some(s) = text_param(p, "origin", C)? {
        let key = "origin";
        o.origin = Origin::from_id(s).ok_or_else(|| bad(C, format!("`{key}` must be one of {}", Origin::ALL.map(Origin::id).join(", "))))?;
    }
    o.sort = switch_or(p, "sortPaths", false, C)?;
    o.inside_first = switch_or(p, "insideFirst", false, C)?;
    Ok(o)
}

/// Check the HP-GL options in `p` alone, without a document ([`check`] checks the artboards too).
pub(super) fn check_options(p: &Value) -> Result<()> {
    parse(p).map(drop)
}

/// A `#rrggbb` color.
fn hex(v: &Value) -> Option<[u8; 3]> {
    let s = v.as_str()?.strip_prefix('#').filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let byte = |i: usize| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// Check the HP-GL options and the artboard choice in `p` for an export of `doc`, as the export
/// reads them, without exporting (dialogs keep themselves open on an error). The files of links are
/// looked for from `base`, and are read only to measure the bounds of the art.
pub fn check(doc: &Document, p: &Value, base: LinkBase<'_>) -> std::result::Result<(), String> {
    let run = || -> Result<()> {
        parse(p)?;
        let passes = |doc: &Document| with_plotted(doc, p, |_, _| Ok(()));
        if super::encode::use_artboards(C, p)? == Some(false) { measured_full(doc, base, passes) } else { passes(doc) }
    };
    run().map_err(|e| e.to_string())
}

/// The pen table an export of `doc` with the options and artboard choice in `p`, and no `pens`,
/// uses: pen 1's color first, as `#rrggbb` colors. Placed documents are resolved from `base`, as in
/// the export. Linked images are not opened. Empty when nothing is plotted; an error when the
/// options or the artboard choice are refused.
pub fn automatic_pens(doc: &Document, p: &Value, base: LinkBase<'_>) -> std::result::Result<Vec<String>, String> {
    measured_full(doc, base, |full| used_pens(full, p)).map(|(pens, _)| pens).map_err(|e| e.to_string())
}

/// [`automatic_pens`] of `doc`, whose links have their files back, and whether the art has more colors
/// than a plot has pens.
pub(super) fn used_pens(doc: &Document, p: &Value) -> Result<(Vec<String>, bool)> {
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.remove("pens");
    }
    // The order the paths are drawn in doesn't change which pen a color gets.
    let opts = HpglOptions { sort: false, inside_first: false, ..parse(&q)? };
    with_plotted(doc, &q, |doc, regions| {
        let plots = vectorcraft_cad::hpgl::export_regions(doc, &opts, &regions).map_err(|e| bad(C, e))?;
        let many = plots.iter().any(|plot| plot.warnings.iter().any(|w| w == MANY_COLORS));
        let pens = plots.first().map(|plot| plot.pens.as_slice()).unwrap_or_default();
        Ok((pens.iter().map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")).collect(), many))
    })
}

/// Run `f` on the document an export of `doc` with `p` plots and the regions of its plots: with
/// `useArtboards: false`, a copy of `doc` whose one artboard is the bounds of the visible art.
/// Like the export, it refuses `rect`, leaves out an opacity-mask or symbol editing layer, leaves
/// template sublayers out of the appearance of the layer that holds them, and measures the bounds
/// without the art a plot draws nothing for.
fn with_plotted<T>(doc: &Document, p: &Value, f: impl FnOnce(&Document, Vec<Rect>) -> Result<T>) -> Result<T> {
    let format = super::format("hpgl").ok_or_else(|| bad(C, "no HP-GL format"))?;
    super::encode::page_rect(format, p)?;
    let doc = &*doc.without_edit_modes();
    let doc = &*doc.without_template_sublayers();
    let use_artboards = super::encode::use_artboards(C, p)?;
    let brushes = vectorcraft_brush::BrushLookup::default();
    let left_out = |n: &Node| vectorcraft_cad::hpgl::write::plots_nothing(doc, &brushes, n);
    // This measures the art as `doc` holds it and opens no placed files: the callers gave it theirs back.
    if use_artboards == Some(false)
        && let Some((art, q)) = super::encode::art_page(C, format.id, doc, p, LinkBase::default(), true, left_out)?
    {
        let (_, regions) = boards(&art, &q, None)?;
        return f(&art, regions);
    }
    let (_, regions) = boards(doc, p, use_artboards)?;
    f(doc, regions)
}

/// The artboards a plot of `doc` covers and their regions: the chosen artboard (default the
/// first), or with `use_artboards` each chosen one (default all).
fn boards(doc: &Document, p: &Value, use_artboards: Option<bool>) -> Result<(Vec<usize>, Vec<Rect>)> {
    let f = super::format("hpgl").ok_or_else(|| bad(C, "no HP-GL format"))?;
    let pick: ArtboardPick = super::encode::options(f, p)?;
    let n = doc.artboards.len();
    let boards = match use_artboards {
        Some(true) => pick.resolve(n).map_err(|e| bad(C, e))?.unwrap_or_else(|| (0..n).collect()),
        _ => vec![pick.one(n).map_err(|e| bad(C, e))?],
    };
    if boards.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    let regions = boards
        .iter()
        .map(|&b| doc.artboards.get(b).map(|a| a.rect).ok_or_else(|| bad(C, format!("no artboard {}", b + 1))))
        .collect::<Result<Vec<_>>>()?;
    // The writer's own region check, so a dialog's check refuses what the writer refuses.
    for r in &regions {
        vectorcraft_cad::hpgl::write::check_region(*r).map_err(|e| bad(C, e))?;
    }
    Ok((boards, regions))
}

/// The warning that `out`, the plot of artboard `board` of `doc`, is empty or leaves art out, with the
/// reasons. `None` for a plot with lines that leaves none out. A document with more than one artboard
/// has the number of the empty one in it.
fn left_out_warning(doc: &Document, board: usize, out: &HpglOutput) -> Option<String> {
    let left_out = out.left_out;
    let reasons = [
        (left_out.off, "art off the artboard"),
        (left_out.hidden, "hidden or non-printing art"),
        (left_out.unpainted, "art with no visible fill or stroke"),
    ];
    let reasons: Vec<&str> = reasons.into_iter().filter(|(holds, _)| *holds).map(|(_, reason)| reason).collect();
    let list = match reasons.split_last() {
        None => None,
        Some((last, [])) => Some((*last).to_string()),
        Some((last, first)) => Some(format!("{} and {last}", first.join(", "))),
    };
    let number = board + 1;
    match (out.empty, list, doc.artboards.len() > 1) {
        (true, Some(list), true) => Some(format!("the plot of artboard {number} is empty: it leaves out {list}")),
        (true, Some(list), false) => Some(format!("the plot is empty: it leaves out {list}")),
        (true, None, true) => Some(format!("the plot of artboard {number} is empty")),
        (true, None, false) => Some("the plot is empty".to_string()),
        (false, list, _) => list.map(|list| format!("the plot leaves out {list}")),
    }
}

/// Encode `doc` as HP-GL: a plot of the chosen artboard (default the first), or with
/// `use_artboards` one plot per chosen artboard (default all), with one pen numbering for them all.
pub(super) fn encode(doc: &Document, p: &Value, use_artboards: Option<bool>) -> Result<Encoded> {
    let opts = parse(p)?;
    let (boards, regions) = boards(doc, p, use_artboards)?;
    let plots = vectorcraft_cad::hpgl::export_regions(doc, &opts, &regions).map_err(|e| bad(C, e))?;
    let mut enc = Encoded::default();
    // An empty plot is reported first: the status bar shows the first warning.
    let mut left_out: Vec<(bool, String)> =
        boards.iter().zip(&plots).filter_map(|(b, out)| Some((!out.empty, left_out_warning(doc, *b, out)?))).collect();
    left_out.sort_by_key(|(drawn, _)| *drawn);
    enc.add_warnings(left_out.iter().map(|(_, w)| w.as_str()));
    for (b, out) in boards.into_iter().zip(plots) {
        enc.files.push((Some(b), out.bytes));
        for w in out.warnings {
            if !enc.warnings.contains(&w) {
                enc.warnings.push(w);
            }
        }
        enc.add_setting_notes(out.setting_notes);
    }
    let regions: Vec<craft_geom::Rect> = enc.files.iter().filter_map(|(b, _)| b.and_then(|b| doc.artboards.get(b))).map(|a| a.rect).collect();
    enc.warnings.extend(crate::cmd::fonts::export_type_warnings(doc, &doc.layers, Some(&regions)));
    enc.areas = Some(regions);
    enc.held = super::HeldArt { hidden: super::HiddenArtwork::Omitted, masks: false, tiles: false, non_printing: false };
    Ok(enc)
}
