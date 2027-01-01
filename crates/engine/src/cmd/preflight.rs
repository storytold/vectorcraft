//! Production preflight: the existing output-aware type walk, linked-file probes and image
//! resolution calculation, returned as findings that the interface can locate and recheck.

use std::collections::BTreeSet;
use std::collections::btree_map::Entry;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_text::{FontDb, FontMatch};

use super::links::{LinkBase, LinkContents, PlateChecks, Scanned, Status, check_plate_links, document_statuses, plate_links, unread_links};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, number_or, text_param};

const COMMAND: &str = "document.preflight";
const KINDS: [&str; 4] = ["fonts", "text", "links", "resolution"];

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "document.preflight",
        "Production Preflight",
        [],
        None,
        "{output?: pdf|print|screen (pdf), minPpi?: 1..9600 (300, or 96 for screen), artboards?: [index, …] (0-based whole numbers; default all), savedPrintScope?: bool (false, print only; omit artboards when true)} check the selected output without writing files or editing the document; print reuses the saved print settings with these artboards by default. savedPrintScope uses the saved Print Artboards mode and reports the printed artboard indices (null when Ignore Artboards). pdf and screen check visible artwork on their selected artboards. Reuses output-aware font, overflow and omitted Ruby reading checks, Links file status and image.info effective resolution. Resource findings locate their first visible canvas owner; resolution inside resource art is reported as not checked because its placed scale can differ. A text finding with code `rubyOmitted` means the selected output omitted Ruby readings to keep layout bounded. → {output, minPpi, artboards, savedPrintScope? (true for the saved scope), checks: [{kind: fonts|text|links|resolution, status: passed|failed|notChecked, count, notChecked}], findings: [{kind, code, ids (canvas objects), name, detail?, sourceId?, effectivePpi?, threshold?}], outputWarnings (print: the print preview's warnings; pdf: in a CMYK document, the PDF export's warning about its RGB colors and images with the default settings, Output › Color conversion › No conversion, which writes RGB images in RGB; the check uses the same linked image contents as PDF export and rechecks images shown as saved previews), limitations}; a pass covers only these checks, not certification of a produced file",
        has_doc,
        check
    )]
}

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    check_with_plates(s, p, None, None, None)
}

impl Session {
    /// Snapshot cached print sources for content verification on the panel's job runner.
    pub fn preflight_print_link_check(&mut self) -> Option<impl FnOnce() + Send + use<>> {
        self.preflight_print_art.start_link_check()
    }

    /// Invalidate the cached print report's artwork when its worker finds changed content.
    pub fn poll_preflight_print_links(&mut self) -> bool {
        self.preflight_print_art.poll_link_check()
    }

    /// Refresh the desktop panel using its cached print artwork and the link worker's content checks. A
    /// linked file that the worker has not compared yet counts as not checked.
    /// Cached print sources are checked by metadata here and by fingerprint in the panel's job.
    pub fn preflight_panel_report(&mut self, p: &Value) -> Result<Value> {
        self.link_checks_requested = true;
        let contents = self.link_contents();
        let checks = if let Some(checks) = self.scanned_plate_links() {
            checks.clone()
        } else {
            let links = plate_links(&self.doc()?.doc);
            if let Some(checks) = self.scanned_plate_links_after_edit(&links) {
                checks.clone()
            } else {
                PlateChecks { pending: links.into_iter().flat_map(|link| link.ids).collect(), ..PlateChecks::default() }
            }
        };
        if p.get("output").and_then(Value::as_str) == Some("print") {
            let mut cache = std::mem::take(&mut self.preflight_print_art);
            let report = check_with_plates(self, p, Some(checks), Some(contents.as_ref()), Some(&mut cache));
            self.preflight_print_art = cache;
            report
        } else {
            self.preflight_print_art = Default::default();
            check_with_plates(self, p, Some(checks), Some(contents.as_ref()), None)
        }
    }
}

/// Adds the statuses of the links of `art`, prepared from the document `doc`, to `statuses`, those of `doc`.
/// An object whose file was not compared for the art keeps its status in the document, unless its file was
/// read only for the art: the art then shows that file. `uncompared`, the objects of `doc` whose files were
/// not compared, gets those that only the art has and loses those whose status the art gives.
fn add_art_statuses(
    statuses: &mut LinkStatuses,
    doc: &Document,
    art: &Document,
    base: LinkBase,
    scanned: Scanned,
    uncompared: &mut BTreeSet<NodeId>,
) {
    let mut unknown = BTreeSet::new();
    let found = document_statuses(art, base, Some(scanned), &mut unknown);
    let unread = if unknown.is_empty() { BTreeSet::new() } else { unread_links(doc) };
    for (id, status) in found {
        // The document shows its preview, and the art the file.
        let read_for_art = !status.2 && statuses.get(&id).is_some_and(|own| own.2);
        if !unknown.contains(&id) || unread.contains(&id) || read_for_art {
            statuses.insert(id, status);
            uncompared.remove(&id);
        } else if let Entry::Vacant(new) = statuses.entry(id) {
            new.insert(status);
            uncompared.insert(id);
        }
    }
}

/// The code of the finding for a linked file with this `status`. `None` when nothing is found.
fn link_code(status: Status) -> Option<&'static str> {
    match status {
        Status::Missing => Some("missingLink"),
        Status::Modified => Some("modifiedLink"),
        Status::Ok => None,
    }
}

/// The report. `checks` and `contents` are what the link watch's worker found of plate files and of linked
/// files. Without them the files are read now.
fn check_with_plates(
    s: &mut Session,
    p: &Value,
    checks: Option<PlateChecks>,
    contents: Option<&LinkContents>,
    cache: Option<&mut super::print::PreviewArtCache>,
) -> Result<Value> {
    let output = text_param(p, "output", COMMAND)?.unwrap_or("pdf");
    if !matches!(output, "pdf" | "print" | "screen") {
        return Err(bad(COMMAND, "output must be pdf, print or screen"));
    }
    let min_ppi = number_or(p, "minPpi", if output == "screen" { 96.0 } else { 300.0 }, COMMAND)?;
    if !min_ppi.is_finite() || !(1.0..=9600.0).contains(&min_ppi) {
        return Err(bad(COMMAND, "minPpi must be from 1 to 9600"));
    }
    let saved_scope = match p.get("savedPrintScope") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(saved)) => *saved,
        _ => return Err(bad(COMMAND, "savedPrintScope must be a boolean")),
    };
    let listed = p.get("artboards").filter(|v| !v.is_null());
    if saved_scope && (output != "print" || listed.is_some()) {
        return Err(bad(COMMAND, "savedPrintScope requires Print output without an artboard range"));
    }
    let indices = if saved_scope {
        Vec::new()
    } else {
        match listed {
            Some(v) => super::panelcmds::listed_artboards(&s.doc()?.doc, v, "artboards", COMMAND)?,
            None => (0..s.doc()?.doc.artboards.len()).collect(),
        }
    };
    let st = s.doc()?;
    let checks = checks.unwrap_or_else(|| check_plate_links(&plate_links(&st.doc), LinkBase::of(st), None));
    let scanned = Scanned { plates: &checks.changed, contents };
    // The links whose plate files wait for their check are in `checks.pending`, whatever the art shows.
    let mut uncompared = BTreeSet::new();
    let mut statuses = document_statuses(&st.doc, LinkBase::of(st), Some(scanned), &mut uncompared);
    let context = if output == "print" {
        let context = super::print::preflight_context(s, (!saved_scope).then_some(indices.as_slice()), cache, &checks.changed)?;
        // A placement reduced to its preview no longer carries a link in the prepared art.
        // Its original status still explains the fallback.
        add_art_statuses(&mut statuses, &st.doc, &context.art, LinkBase::of(st), scanned, &mut uncompared);
        context
    } else {
        let pages = indices.iter().filter_map(|i| st.doc.artboards.get(*i).map(|a| (a.rect, craft_geom::Affine::IDENTITY))).collect();
        let warnings = if output == "pdf" { cmyk_document_warning(st, &indices, &statuses).into_iter().collect() } else { vec![] };
        super::print::PreflightContext {
            art: st.doc.without_edit_modes(),
            layers: vectorcraft_pdf::PrintLayers::Visible,
            bitmap: false,
            pages,
            warnings,
            saved_artboards: None,
        }
    };
    let areas = context.pages.iter().map(|(r, _)| *r).collect::<Vec<_>>();
    let _reads = (output == "print").then(|| context.art.use_prepared_placed_reads());
    let (doc, incomplete) = super::print::inspect_print_placements(&context.art, context.bitmap);
    let mut layers = doc.layers.clone();
    vectorcraft_pdf::keep_layers(&mut layers, context.layers);
    let typed = super::fonts::preflight_type(&doc, &layers, &areas, output == "print");
    let mut output_warnings = super::print::fallback_warnings(&typed.fallbacks);
    output_warnings.extend(incomplete.filter(|_| typed.fallbacks.uninspected).map(str::to_owned));
    output_warnings.extend(context.warnings);
    let mut findings = vec![];
    let db = FontDb::global();
    for (font, ids) in typed.fonts {
        let code = match db.resolve(&font.0, &font.1).map(|(_, m)| m) {
            None | Some(FontMatch::Missing) => "missingFont",
            Some(FontMatch::Style) => "substitutedFont",
            _ => continue,
        };
        findings.push(
            json!({ "kind": "fonts", "code": code, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "name": super::fonts::font_label(&font) }),
        );
    }
    for id in typed.overflow {
        findings.push(finding("text", "overflow", id, &doc));
    }
    for id in typed.ruby_omitted {
        findings.push(finding("text", "rubyOmitted", id, &doc));
    }
    let (mut links_unchecked, mut resolution_unchecked) = (0usize, 0usize);
    let code_of = |source: &NodeId| statuses.get(source).and_then(|(status, _, _)| link_code(*status));
    // A copy in a symbol variant's art is reported as the object of the symbol's art.
    let sources = doc.variant_sources(&typed.images.keys().copied().filter(|source| code_of(source).is_some()).collect());
    for (source, owner) in typed.images {
        if statuses.contains_key(&source) {
            if let Some(code) = code_of(&source) {
                let mut f = finding("links", code, owner, &doc);
                f["sourceId"] = json!(sources.get(&source).unwrap_or(&source).0);
                findings.push(f);
            } else if uncompared.contains(&source) || checks.pending.contains(&source) {
                links_unchecked += 1;
            }
        }
        // A vector placed document has no single bitmap resolution. Its embedded artwork, and
        // resources with their own coordinate systems, must never be certified at a local scale.
        if doc.node(source).is_none() || source != owner {
            resolution_unchecked += 1;
            continue;
        }
        let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node(source).map(|n| &n.kind) else {
            resolution_unchecked += 1;
            continue;
        };
        // The saved preview's pixels cannot establish the placed artwork's resolution.
        if doc.is_placed_preview(&im.key) {
            resolution_unchecked += 1;
            continue;
        }
        let bounds = doc.node(source).and_then(|n| vectorcraft_render::painted_bounds(&doc, n));
        // A distorted image is measured at its middle, as Link Info measures it.
        let xf = doc.node(source).and_then(vectorcraft_doc::image_quad::nearest_affine).unwrap_or(im.xf);
        let ppi = context
            .pages
            .iter()
            .filter(|(area, _)| bounds.is_some_and(|b| area.intersect(b).area() > 0.0))
            .map(|(_, to_page)| super::place::effective_ppi(*to_page * xf))
            .reduce(|[a, b], [c, d]| [a.min(c), b.min(d)]);
        let Some(ppi) = ppi else {
            resolution_unchecked += 1;
            continue;
        };
        // Inverting the placed-size transform can round an exact threshold slightly down.
        if ppi.iter().any(|n| !n.is_finite() || *n <= 0.0) {
            resolution_unchecked += 1;
        } else if ppi.iter().any(|n| *n < min_ppi * (1.0 - 1e-9)) {
            let mut f = finding("resolution", "lowResolution", owner, &doc);
            f["effectivePpi"] = json!(ppi);
            f["threshold"] = json!(min_ppi);
            findings.push(f);
        }
    }
    let checks = KINDS.map(|kind| {
        let count = findings.iter().filter(|f| f["kind"] == kind).count();
        let not_checked = match kind {
            "links" => links_unchecked,
            "resolution" => resolution_unchecked,
            _ => 0,
        };
        let status = if count > 0 {
            "failed"
        } else if not_checked > 0 {
            "notChecked"
        } else {
            "passed"
        };
        json!({ "kind": kind, "status": status, "count": count, "notChecked": not_checked })
    });
    let artboards = if saved_scope { context.saved_artboards } else { Some(indices) };
    let mut report = json!({
        "output": output, "minPpi": min_ppi, "artboards": artboards, "checks": checks,
        "findings": findings, "outputWarnings": output_warnings,
        "limitations": ["These checks do not certify an exported file.", "Resolution inside symbols, patterns, brushes, opacity masks and placed documents is not checked."]
    });
    if saved_scope {
        report["savedPrintScope"] = json!(true);
    }
    Ok(report)
}

/// The links' statuses as [`super::links::statuses`] gives them.
type LinkStatuses = std::collections::BTreeMap<NodeId, (super::links::Status, Option<String>, bool)>;

/// The document, revision, artboards, link statuses and stroke trimming key of the last
/// [`cmyk_document_warning`], and its answer.
type CmykCheck = ((u64, u64, Vec<usize>, LinkStatuses, u64), Option<String>);

thread_local! {
    static CMYK_CHECKED: std::cell::RefCell<Option<CmykCheck>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    pub(crate) static CMYK_EXPORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The PDF export's warning about the RGB colors and images of the CMYK document of `st`, for the
/// pages of `artboards` with the default PDF settings (Output › Color conversion › No conversion,
/// which writes RGB images in RGB); `None` for an RGB document, or when it has none of either. The
/// export runs in memory and caches its warning by document revision, artboards, link statuses
/// and stroke trimming.
/// Links shown as previews are checked on every call. A failed export produces a warning
/// with the error, and the next check tries the export again.
fn cmyk_document_warning(st: &crate::DocState, artboards: &[usize], statuses: &LinkStatuses) -> Option<String> {
    if st.doc.color_mode != vectorcraft_doc::ColorMode::Cmyk || artboards.is_empty() {
        return None;
    }
    let has_preview = statuses.values().any(|(_, _, preview)| *preview);
    let key = (!has_preview).then(|| (st.uid, st.revision, artboards.to_vec(), statuses.clone(), vectorcraft_render::effects::stroke::trim_key()));
    if let Some(key) = &key
        && let Some(warning) = CMYK_CHECKED.with_borrow(|c| c.as_ref().filter(|(k, _)| k == key).map(|(_, w)| w.clone()))
    {
        return warning;
    }
    #[cfg(test)]
    CMYK_EXPORTS.with(|n| n.set(n.get() + 1));
    let p = json!({ "preserveEditing": false, "artboards": artboards });
    let base = super::links::LinkBase::of(st);
    match super::fileio::pdf::encode_with_base("document.exportPdf", &st.doc.without_edit_modes(), &p, base) {
        Ok((_, notes)) => {
            let warning = notes.into_iter().map(|n| n.text).find(|t| t.starts_with(vectorcraft_pdf::CMYK_DOCUMENT));
            if let Some(key) = key {
                CMYK_CHECKED.set(Some((key, warning.clone())));
            }
            warning
        }
        // Not kept: the next check tries again.
        Err(e) => Some(format!("the RGB colors and images of this CMYK document were not checked: {e}")),
    }
}

fn finding(kind: &str, code: &str, id: NodeId, doc: &vectorcraft_doc::Document) -> Value {
    json!({ "kind": kind, "code": code, "ids": [id.0], "name": doc.node(id).map(|n| n.display_name()).unwrap_or_else(|| id.0.to_string()) })
}

#[cfg(test)]
mod tests;
