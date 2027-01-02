//! Document Tools (`addon.document.*`), a built-in add-on: Save a Timestamped Copy writes a copy of
//! the document named with the date and time through File › Save a Copy's save; New Symbols from
//! Layers makes a symbol of each layer's art as New Symbol does; Export All Open Documents writes a
//! copy of every open document to one folder as Save a Copy does (#4920); Batch Trace Folder traces
//! each image of a folder and saves the results to another ([`batch_trace`], #4921); Flood Fill
//! Artboards puts an artboard-sized rectangle on a layer of its own ([`flood_fill`]). Its submenu
//! (Object › Plug-ins › Document Tools) is the UI's.

mod batch_trace;
mod flood_fill;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind, SymbolRegistration};

use super::super::brushsym::{instance_in_place, normalize, place_xf, store_symbol};
use super::super::fileio::{self, SaveMode};
use super::super::object::CopyCount;
use super::super::{CommandSpec, always, bad, checked_ids_param, clock_date, cmd, date_param, has_doc, str_param, switch_or};
use crate::{Result, Session};

/// The most numbers (`-2`, `-3`…) tried after a timestamped name that is taken.
const MAX_NUMBER: u32 = 999;

/// The error of [`save_numbered`] for a document saved, not copied, when no name is left.
const RESULT_NAMES_TAKEN: &str = "every numbered name for the result is taken";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.document.saveTimestampedCopy",
            "Save a Timestamped Copy",
            ["Object", "Plug-ins", "Document Tools"],
            None,
            "{folder? (default: the document's own folder; needed for a document never saved), format?: vectorcraft|pdf|svg|svgz|ai|eps (default: the document's own, else vectorcraft), time?: Unix seconds (default: now)} write a copy of the document named <name>_YYYY-MM-DD_HH-MM.<ext> (the date and time in UTC; -2, -3… added when that name, or the name of an artboard file the copy writes beside it, is taken, so neither is replaced; an image that an SVG copy links to is named after its content instead) as File › Save a Copy writes it: the document keeps its path, title and modified state, and no undo step is made. Off where there is no clock (the web) → {path, format, bytes, warnings}",
            has_clock,
            save_timestamped_copy
        ),
        cmd!(
            "addon.document.exportAllOpen",
            "Export All Open Documents",
            ["Object", "Plug-ins", "Document Tools"],
            None,
            "{folder, format?: vectorcraft|pdf|svg|svgz|ai|eps (default: pdf)} write a copy of every open document, in tab order, to `folder` as File › Save a Copy writes it, each named after its document (<name>.<ext>; -2, -3… added when that name is taken, so no file is replaced), one self-contained file each with all of its art (images embedded or included, every artboard; no remembered save options apply): every document keeps its path, title and modified state, and no undo step is made. A document that can't be written is listed in `failed` and the others are still written; the active document stays active → {files: [{title, path, warnings}], failed: [{title, error}], format}",
            has_doc,
            export_all_open
        ),
        cmd!(
            "addon.document.batchTraceFolder",
            "Batch Trace Folder",
            ["Object", "Plug-ins", "Document Tools"],
            None,
            "{folder, destinationFolder, preset?: name (imageTrace.presets; default: Default), expand?: false (true: trace and expand, as Make and Expand), format?: vectorcraft (default)|svg|pdf|ai|eps, includeSubdirs?: false} open each image in folder (png, jpg, tif, bmp, gif, webp, psd), select it, trace it with the preset, save it into destinationFolder as <name>.<ext> (-2, -3… added when that name is taken, so no file is replaced) and close it again, whether it traced or not; the document that was active stays active. Optional settings use their defaults only when omitted; null and values of the wrong type return an error before any image is opened. Caps: 500 images, 8 folder levels; a folder with more than 1,000 entries is refused. Not on the web (no file system) → {traced: [{path, output}], failed: [{path, error}], format} (#4921)",
            always,
            batch_trace::batch_trace_folder
        ),
        cmd!(
            "addon.document.symbolsFromLayers",
            "New Symbols from Layers",
            ["Object", "Plug-ins", "Document Tools"],
            None,
            "{layers?: [layer id…] (top-level layers; default: those highlighted in the Layers panel when two or more are, else every one), replace?: bool (false: the art stays; true: each layer's art is replaced by an instance of its symbol in the same place)} make one symbol of each layer's art as symbol.new makes one (registration in the centre), named after the layer (with a number added when a symbol has that name), as one undo step. Layers with no art are skipped, and with replace so are locked layers; with replace the instances are selected; an error when the copies of opacity masks that objects share would hold more than 250,000 objects for all the layers together → {symbols: [name…], ids: [instance id…] (with replace), skipped: [{layer, name, reason: \"empty\"|\"locked\"}…]}",
            has_doc,
            symbols_from_layers
        ),
        cmd!(
            "addon.document.floodFillArtboards",
            "Flood Fill Artboards",
            ["Object", "Plug-ins", "Document Tools"],
            None,
            "{artboards?: [index…] (default: the active artboard), all?: bool (true: every artboard; not with artboards), activeArtboard?: n (0-based index of an existing artboard; the journal records that default here, for a replay; takes precedence over the view's active artboard; ignored when artboards is given or all is true; omitted from recorded actions), color?: color (\"#rrggbb\", {c,m,y,k}, … as the paint commands take, #rrggbbaa and #rgba refused, as is a component too large to be finite; explicit RGB colors convert to the document's color model as paint.setFill does; default: the current fill, using the live fill after earlier batch steps or the fill the preview began with in a Flood Fill preview, an error when that is None), keepModel?: bool (as paint.setFill: true keeps an explicit RGB color in RGB), layer?: name (default: \"Flood Fill\"; trimmed, nonempty, at most 255 characters after trimming)} add an editable rectangle exactly the size of each artboard, painted with the color and no stroke, on top of the top-level layer of that name, made at the bottom of the layers when there is none. A destination layer that holds a clipping mask is rejected before any edit. A layer that already exists keeps its lock and visibility; the rectangles are selected unless that layer is locked, hidden or a template, in which case the prior selection stays. The current layer stays as it was. One undo step. Params must be an object or null (omitted options). Every option used is checked: null and values of the wrong type are errors. Refused in isolation mode or while a symbol, pattern or opacity mask is edited → {ids: [rectangle id…], layer: layer id, created: bool (a new layer was made)}",
            flood_fill_enabled,
            flood_fill::flood_fill_artboards
        ),
    ]
}

fn flood_fill_enabled(s: &Session) -> std::result::Result<(), String> {
    super::super::maskedit::outside_mask_editing(s)?;
    let st = s.active().ok_or("no document open")?;
    if st.doc.artboards.is_empty() {
        return Err("the document has no artboards".into());
    }
    if st.doc.symbol_edit.is_some() {
        return Err("finish editing the symbol before filling artboards".into());
    }
    if st.doc.pattern_edit.is_some() {
        return Err("finish editing the pattern before filling artboards".into());
    }
    if st.isolation.is_some() {
        return Err("exit isolation mode before filling artboards".into());
    }
    Ok(())
}

/// A document is open and the time can be told.
fn has_clock(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    vectorcraft_doc::metadata::output_time().map(|_| ()).ok_or_else(|| "there is no clock here".into())
}

/// Saves the active document in `mode` with `params` to `<base>.<ext>` in `folder`, or to
/// `<base>-2.<ext>`, `<base>-3.<ext>`… when a file of the save is there by `taken`, or by the time it
/// is written: no file is replaced ([`fileio::save_to_new_names`]) → the path and the save's reply.
fn save_numbered(
    s: &mut Session,
    mode: SaveMode,
    [folder, base, ext]: [&str; 3],
    mut params: Value,
    taken: &dyn Fn(&str) -> bool,
) -> Result<(String, Value)> {
    for i in 1..=MAX_NUMBER {
        let name = if i == 1 { format!("{base}.{ext}") } else { format!("{base}-{i}.{ext}") };
        let path = std::path::Path::new(folder).join(name).to_string_lossy().into_owned();
        if taken(&path) {
            continue;
        }
        params["path"] = json!(path);
        let mut saved = None;
        if mode == SaveMode::Copy {
            saved = fileio::save_to_new_names(s, mode, &params, taken)?;
        } else {
            // Run as a command of its own: the date it stamps joins its journal entry, not the entry
            // of the command running.
            s.execute_with(mode.command(), &params, |s, _, p| {
                saved = fileio::save_to_new_names(s, mode, p, taken)?;
                Ok(saved.clone().unwrap_or_default())
            })?;
        }
        if let Some(saved) = saved {
            return Ok((path, saved));
        }
    }
    Err(bad(mode.command(), if mode == SaveMode::Copy { "every numbered name for the copy is taken" } else { RESULT_NAMES_TAKEN }))
}

/// Checks whether the name is taken: by any directory entry, a link that leads nowhere included,
/// when the path or its parent folder can be written. If neither can be written, the name counts as
/// free without looking up the entry.
fn is_taken(path: &str) -> bool {
    let may_write = |path: &str| crate::file_access::check_write_unguarded(path).is_ok();
    let at = std::path::Path::new(path);
    (may_write(path) || at.parent().is_some_and(|folder| may_write(&folder.to_string_lossy()))) && std::fs::symlink_metadata(at).is_ok()
}

fn save_timestamped_copy(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.document.saveTimestampedCopy";
    let st = s.doc()?;
    let format = match crate::cmd::recorded_text(p, "format", C)? {
        Some(f) => fileio::save_format(Some(f), None),
        // A document opened from a format Save doesn't write (a picture, a drawing) copies as native.
        None => fileio::save_format(Some(st.format), None).or_else(|_| fileio::save_format(None, None)),
    }
    .map_err(|e| bad(C, e))?;
    let folder = match crate::cmd::recorded_text(p, "folder", C)?.filter(|f| !f.trim().is_empty()) {
        Some(f) => f.to_string(),
        None => st
            .path
            .as_deref()
            .and_then(|path| std::path::Path::new(path).parent())
            .map(|f| f.to_string_lossy().into_owned())
            .filter(|f| !f.is_empty())
            .ok_or_else(|| bad(C, "the document has never been saved: give `folder`"))?,
    };
    let stem = st.written_stem();
    let given = date_param(p, "time", C)?;
    let t = clock_date(s, "time", given).ok_or_else(|| bad(C, "there is no clock here: give `time` (Unix seconds)"))?;
    let [y, mo, d, h, mi, _] = vectorcraft_doc::metadata::civil(t);
    let base = format!("{stem}_{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}");
    let (_, saved) = save_numbered(s, SaveMode::Copy, [&folder, &base, format.extensions[0]], json!({ "format": format.id }), &is_taken)?;
    Ok(saved)
}

/// The save options of every copy, given in full so that no document's remembered options (linked
/// SVG images, a PDF page range, separate artboard files) apply: one self-contained file per
/// document with all of its art. Each format reads only the options it has, and `range` is left
/// out of SVG, where it would pick artboards over `useArtboards`.
fn copy_options(format: &str) -> Value {
    match format {
        "svg" | "svgz" => json!({ "images": "embed", "useArtboards": false }),
        "pdf" => json!({ "range": "all" }),
        "eps" => json!({ "includeLinkedFiles": true, "useArtboards": false }),
        "ai" | "ait" => json!({ "range": "all", "includeLinked": true, "separateArtboards": false }),
        _ => json!({ "includeLinked": true, "separateArtboards": false }),
    }
}

fn export_all_open(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.document.exportAllOpen";
    let format = crate::cmd::recorded_text(p, "format", C)?.unwrap_or("pdf");
    let format = fileio::save_format(Some(format), None).map_err(|e| bad(C, e))?;
    let folder = str_param(p, "folder").map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(C, "give `folder`"))?.to_string();
    let ext = format.extensions.first().copied().ok_or_else(|| bad(C, "the format has no file extension"))?;
    let (mut files, mut failed, mut written) = (vec![], vec![], Vec::<String>::new());
    let active = s.active;
    for i in 0..s.docs.len() {
        // Each document in turn is the one Save a Copy writes; switching tabs this way leaves every
        // document's tool and interaction alone, and the active one comes back below. Its colors
        // are written through its own profiles.
        s.active = Some(i);
        s.sync_front_profiles();
        let Ok(st) = s.doc() else { continue };
        let title = st.doc.title.clone();
        let stem = st.written_stem();
        let params = json!({ "format": format.id, "options": copy_options(format.id) });
        // Names the copies already took count as taken, as do files on disk.
        let taken = |path: &str| written.iter().any(|w| w == path) || is_taken(path);
        match save_numbered(s, SaveMode::Copy, [&folder, &stem, ext], params, &taken) {
            Ok((path, r)) => {
                files.push(json!({ "title": title, "path": r.get("path").unwrap_or(&json!(path)), "warnings": r.get("warnings").cloned().unwrap_or(json!([])) }));
                written.push(path);
            }
            Err(e) => failed.push(json!({ "title": title, "error": e.to_string() })),
        }
    }
    s.active = active;
    s.sync_front_profiles();
    Ok(json!({ "files": files, "failed": failed, "format": format.id }))
}

/// `n` with each layer in it, and itself, made a group of the same art and clipping (a symbol holds
/// no layers, and no ruler guides: a layer's are left out).
fn without_layers(n: &Node) -> Node {
    let mut n = n.clone();
    if let NodeKind::Layer { children, clip, .. } = &n.kind {
        n.kind = NodeKind::Group { children: children.iter().filter(|c| !c.is_ruler_guide()).cloned().collect(), clip: *clip };
    }
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Layer { .. })) {
            *c = Arc::new(without_layers(c));
        }
    }
    n
}

fn symbols_from_layers(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.document.symbolsFromLayers";
    let replace = switch_or(p, "replace", false, C)?;
    let st = s.doc()?;
    let d = &st.doc;
    let layers: Vec<NodeId> = match p.get("layers").filter(|v| !v.is_null()) {
        // The layers highlighted in the Layers panel when two or more are (one is mostly just the
        // current layer), else every one.
        None => {
            let rows = st.highlighted_rows();
            let picked: Vec<NodeId> = d.layers.iter().map(|l| l.id).filter(|id| rows.contains(id)).collect();
            if picked.len() > 1 { picked } else { d.layers.iter().map(|l| l.id).collect() }
        }
        Some(_) => {
            let ids = checked_ids_param(s, p, "layers", C)?;
            if let Some(NodeId(id)) = ids.iter().find(|id| !d.layers.iter().any(|l| l.id == **id)) {
                return Err(bad(C, format!("{id} is no top-level layer")));
            }
            d.layers.iter().map(|l| l.id).filter(|id| ids.contains(id)).collect()
        }
    };
    // Each layer with art: its id and name, the art's roots, and the art ready for a symbol.
    let (mut made, mut skipped) = (vec![], vec![]);
    let mut copies = CopyCount::default();
    for layer in layers.iter().filter_map(|id| d.layers.iter().find(|l| l.id == *id)) {
        let name = layer.display_name();
        // The layer's ruler guides stay where they are.
        let children: Vec<Arc<Node>> = layer.children().into_iter().flatten().filter(|n| !n.is_ruler_guide()).cloned().collect();
        let roots: Vec<NodeId> = children.iter().map(|n| n.id).collect();
        if replace && layer.locked {
            skipped.push(json!({ "layer": layer.id.0, "name": name, "reason": "locked" }));
            continue;
        }
        let art = match children.as_slice() {
            [] => None,
            [one] => Some(without_layers(one)),
            many => Some(without_layers(&Node::group(NodeId(0), many.to_vec()))),
        };
        // A symbol gets a copy of an opacity mask for each object that shares it. Art without bounds makes no symbol.
        if art.as_ref().is_some_and(|art| art.geometric_bounds().is_some()) {
            copies.add_shared(&children)?;
        }
        let ready = art.and_then(|mut art| {
            crate::cmd::threads::keep_shown_text(d, &mut art);
            normalize(d, art).ok()
        });
        match ready {
            Some(ready) => made.push((name, roots, ready)),
            None => skipped.push(json!({ "layer": layer.id.0, "name": name, "reason": "empty" })),
        }
    }
    if made.is_empty() {
        return Ok(json!({ "symbols": [], "ids": [], "skipped": skipped }));
    }
    let (names, ids) = s.edit("New Symbols from Layers", |d, sel| {
        let (mut names, mut ids) = (vec![], vec![]);
        for (name, roots, (art, size, center)) in &made {
            let name = d.unique_symbol_name(name);
            store_symbol(d, art, &name, *size);
            if replace {
                ids.push(instance_in_place(d, roots, &name, place_xf(*center, *size, SymbolRegistration::CENTER))?);
            }
            names.push(name);
        }
        if replace {
            sel.set(ids.iter().copied());
        }
        Ok((names, ids))
    })?;
    Ok(json!({ "symbols": names, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "skipped": skipped }))
}
