//! Window → CSS Properties: the CSS web pages style objects with ([`vectorcraft_svg::css_rules`],
//! which writes each property as SVG export writes it), for the selection or the whole document,
//! and the `.css` file with the pictures of the art it rasterizes.

use std::borrow::Cow;

use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_svg::{CssOptions, CssSheet, WITHOUT_PICTURE, css_rules_with};

use super::fileio::{
    Note, ObjectCrops, OutputCrops, check_files_not_lossy_overwrite, check_replaceable, default_name, encode_with_notes_and_base, lossy_source,
    note_texts, write_export_file,
};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, named_ids, switch_or, targets};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "css.selection",
            "CSS Properties",
            [],
            None,
            "{ids?|id?: [id…] (default: the selection), units?: px|pt|mm|cm|in (default px; 1 px = 1 pt, as in SVG export), position?: false (position: absolute, left and top from the artboard's top-left), dimensions?: true (width, height), unnamed?: true (unnamed objects too, classes named after their kind; false: named objects only), rasterize?: false (art CSS can't describe as background-image: url(<class>.png), its picture, which css.export writes)} the CSS web pages style the objects with, one rule per object back to front (layers and plain groups stand for what they hold): a rectangle's or ellipse's fill as background-color or linear-/radial-gradient(), stroke as border, corners as border-radius; type's font, color, spacing and alignment; opacity, mix-blend-mode, shadows and glows (box-shadow, text-shadow), blur (filter) → {css, rules: [{id, selector, css, unsupported?: why CSS can't describe the art exactly (without rasterize it is written as its box), image?: the PNG it refers to}], skipped: n unnamed objects left out, warnings}",
            has_doc,
            selection
        ),
        cmd!(query "css.generate", "Generate CSS", [], None, "{…options as css.selection} css.selection of every object in the document, without the layer of an opacity mask or a symbol that is being edited; ids and id are not used, and a malformed one is an error", has_doc, generate),
        cmd!(
            "css.export",
            "Export CSS",
            [],
            None,
            "{path?: string, scope?: selection|all (default selection when left out; ids? picks the objects), …options as css.selection, id?: object id (default: the selection), acknowledgeLoss?: bool (write over the file the document was read from although reading it left things out; without it nothing is written)} a path or scope given as anything but a string, null included, is an error, and so is a malformed ids or id with scope all, which does not use them; write the CSS (css.selection, or css.generate for all; with rasterize, an object that holds no art gets no rule, and is an error when nothing else has one; a path without a fill or stroke, also as a clipping path, keeps its rule) to path and, with rasterize, each picture its rules refer to next to it (PNG of what the object draws, with the clips, masks and effects of the groups and layers that hold it, 1 px per point) → {path, bytes, rules: n, images: [path…], warnings}; no path → {data: the CSS, name: <document>.css, rules, images: [{name, dataBase64}], warnings}; warnings are css.selection's and the pictures' as document.export gives them (an image that couldn't be decoded, type in the fallback font or that doesn't fit its frame), each once",
            has_doc,
            export
        ),
    ]
}

/// The CSS options of `p` (its other params are the command's own).
fn options(p: &Value, cmd: &str) -> Result<CssOptions> {
    if !p.is_object() {
        return Ok(CssOptions::default());
    }
    CssOptions::deserialize(p).map_err(|e| bad(cmd, format!("CSS options: {e}")))
}

/// The CSS of objects `ids` of `doc`, the active document or what its output holds, (back to front) with
/// the options of `p`, and with `rasterize` what measured its pictures, which cuts them out.
fn sheet(s: &Session, doc: &Document, p: &Value, ids: Vec<NodeId>, cmd: &str) -> Result<(CssSheet, Option<OutputCrops>)> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let opts = options(p, cmd)?;
    let st = s.doc()?;
    vectorcraft_color::cms::with_active(super::colormgmt::doc_cms(doc), || {
        let ids = doc.paint_order(ids);
        // Only pictures are measured, and only the files they show are opened.
        let pictures = std::cell::RefCell::new(vec![]);
        let sheet = css_rules_with(doc, &ids, &opts, &|n| {
            pictures.borrow_mut().push(n.id);
            None
        });
        let pictures = pictures.into_inner();
        if pictures.is_empty() {
            return Ok((sheet, None));
        }
        let output = OutputCrops::of(doc, &pictures, super::links::LinkBase::of(st));
        let rules = || {
            output.measure(&pictures, |full| {
                with_crops(full, |crops| {
                    css_rules_with(doc, &ids, &opts, &|n| match output.own(&[n.id]) {
                        Some(own) => own.measure(&[n.id], |full| with_crops(full, |crops| crops.get(n.id, opts.position))),
                        None => crops.get(n.id, opts.position),
                    })
                })
            })
        };
        let (mut sheet, opened_clips) = super::rasterfx::with_opened_clip_warning(rules);
        sheet.warnings.extend(opened_clips.map(str::to_owned));
        Ok((sheet, Some(output)))
    })
}

/// What `measure` finds with the crops of the objects of `doc`.
fn with_crops<T>(doc: &Document, measure: impl FnOnce(&ObjectCrops) -> T) -> T {
    let apart = doc.with_read_symbols_apart();
    let drawn = apart.without_template_sublayers();
    let drawn = drawn.with_open_fills_hidden();
    measure(&ObjectCrops::new(&apart, &drawn))
}

/// The active document without the layer of an opacity mask or a symbol that is being edited
/// ([`Document::without_edit_modes`]), and every object of it: its layers.
fn everything(s: &Session) -> Result<(Cow<'_, Document>, Vec<NodeId>)> {
    let doc = s.doc()?.doc.without_edit_modes();
    let ids = doc.layers.iter().map(|l| l.id).collect();
    Ok((doc, ids))
}

fn result(sheet: &CssSheet) -> Value {
    let rules: Vec<Value> = sheet
        .rules
        .iter()
        .map(|r| {
            let mut v = json!({ "id": r.id.0, "selector": r.selector, "css": r.text() });
            if let Some(why) = r.unsupported {
                v["unsupported"] = json!(why);
            }
            if let Some(image) = &r.image {
                v["image"] = json!(image);
            }
            v
        })
        .collect();
    json!({ "css": sheet.text(), "rules": rules, "skipped": sheet.skipped, "warnings": sheet.warnings })
}

fn selection(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    Ok(result(&sheet(s, &s.doc()?.doc, p, ids, "css.selection")?.0))
}

/// Checks the form of the `ids` or `id` that `p` gives a command that exports every object and does
/// not use them: a malformed one is an error, as it is for the selection.
fn unused_ids(p: &Value) -> Result<()> {
    named_ids(p).map(|_| ())
}

fn generate(s: &mut Session, p: &Value) -> Result<Value> {
    unused_ids(p)?;
    let (doc, ids) = everything(s)?;
    Ok(result(&sheet(s, &doc, p, ids, "css.generate")?.0))
}

/// The string `p` gives for `key`, or `None` when `p` leaves it out. Any value given that is not a
/// string, null included, is an error: "`{key}` must be a string".
fn given_text<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    p.get(key).map(|v| v.as_str().ok_or_else(|| bad(cmd, format!("`{key}` must be a string")))).transpose()
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "css.export";
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let scope = given_text(p, "scope", C)?;
    let path = given_text(p, "path", C)?;
    switch_or(p, "acknowledgeLoss", false, C)?;
    let (doc, ids) = match scope.unwrap_or("selection") {
        "selection" => {
            let doc: &Document = &s.doc()?.doc;
            (Cow::Borrowed(doc), targets(s, p)?)
        }
        "all" => {
            unused_ids(p)?;
            everything(s)?
        }
        other => return Err(bad(C, format!("scope must be selection or all (got {other})"))),
    };
    let (mut sheet, output) = sheet(s, &doc, p, ids, C)?;
    let base = super::links::LinkBase::of(s.doc()?);
    // The picture of each rule that refers to one. An object that holds no art gets no rule, and is an
    // error when no other object has one. A path that paints nothing has a box, so it keeps its rule, and
    // so does art that its clips hide.
    let mut pictures = Vec::new();
    let mut paints_nothing = None;
    let mut without_picture = false;
    let unpictured: Vec<NodeId> = sheet.rules.iter().filter(|r| r.image.is_none() && r.unsupported.is_some()).map(|r| r.id).collect();
    let boxes = output.as_ref().map(|output| output.with_boxes(&unpictured)).unwrap_or_default();
    let mut rules = Vec::with_capacity(sheet.rules.len());
    for r in std::mem::take(&mut sheet.rules) {
        if let Some(output) = &output {
            let kept = match &r.image {
                Some(name) => match output.isolated(&[r.id], name) {
                    Some((d, _)) => {
                        pictures.push((name.clone(), encode_with_notes_and_base(&d, "png", &json!({}), base)?));
                        true
                    }
                    None => false,
                },
                None if r.unsupported.is_some() => {
                    let kept = boxes.contains(&r.id);
                    without_picture |= kept;
                    kept
                }
                None => true,
            };
            if !kept {
                paints_nothing.get_or_insert(r.selector);
                continue;
            }
        }
        rules.push(r);
    }
    sheet.rules = rules;
    if !without_picture {
        // It was about objects that have no rule.
        sheet.warnings.retain(|w| w != WITHOUT_PICTURE);
    }
    if sheet.rules.is_empty() {
        if let Some(selector) = paints_nothing {
            return Err(bad(C, format!("{selector} paints nothing to rasterize")));
        }
        let why = if sheet.skipped > 0 {
            "the objects are unnamed: name them, or give unnamed: true"
        } else {
            "no objects to export: select some, or give scope: all"
        };
        return Err(bad(C, why));
    }
    let css = format!("{}\n", sheet.text());
    // Add each warning of the pictures once. What CSS can't describe is a loss.
    let mut images = Vec::new();
    let mut notes: Vec<Note> = sheet.warnings.iter().cloned().map(Note::loss).collect();
    for (name, (png, given)) in pictures {
        images.push((name, png));
        for n in given {
            if !notes.iter().any(|x| x.text == n.text) {
                notes.push(n);
            }
        }
    }
    let warnings = note_texts(&notes);
    let n = sheet.rules.len();
    match path {
        Some(path) => {
            let folder = std::path::Path::new(path).parent();
            let beside = |name: &String| folder.map_or_else(|| name.clone(), |f| f.join(name).to_string_lossy().into_owned());
            let written: Vec<String> = images.iter().map(|(name, _)| beside(name)).collect();
            let primary = lossy_source(s.doc()?, p).map(|source| source.writing(Some("css")));
            let pictures = primary.clone().map(|source| source.writing(Some("png")));
            if let (Some(primary), Some(pictures)) = (&primary, &pictures) {
                check_files_not_lossy_overwrite(primary, [path], C)?;
                check_files_not_lossy_overwrite(pictures, written.iter().map(String::as_str), C)?;
            }
            check_replaceable(std::iter::once(path).chain(written.iter().map(String::as_str)))?;
            write_export_file(path, css.as_bytes(), None, primary.as_ref().map(|source| (source, C)))?;
            for (at, (_, bytes)) in written.iter().zip(&images) {
                // An image's path may have come to lead to that file since.
                write_export_file(at, bytes, None, pictures.as_ref().map(|source| (source, C)))?;
            }
            Ok(json!({ "path": path, "bytes": css.len(), "rules": n, "images": written, "warnings": warnings }))
        }
        None => {
            let images: Vec<Value> =
                images.iter().map(|(name, bytes)| json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })).collect();
            let name = default_name(&s.doc()?.title_file_stem(), "css");
            Ok(json!({ "data": css, "name": name, "rules": n, "images": images, "warnings": warnings }))
        }
    }
}
