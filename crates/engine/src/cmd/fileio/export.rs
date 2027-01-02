//! `document.export`, `document.serialize`, `document.exportSelection`, `document.exportForOffice`.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::live::MAX_GENERATED;
use vectorcraft_doc::{AppearanceItem, ChangedMasks, Document, Node, NodeId, NodeKind, Symbol, SymbolBoxes};
use vectorcraft_render::effects::expanded_live_group_charged;
use vectorcraft_render::effects::rendered::{can_render, members_rendered_warning_in, places_rendered_members, rendered_warnings, renders};
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, without_lobe_fallback};

use crate::DocState;

use super::super::clipboard::resources::{ArtUsers, cut_to_layers, retain_art_symbols_and_patterns};
use super::super::links::{LinkBase, LinkPaths};
use super::super::place::document::{PlacedLinks, placed_links, with_placed_files};
use super::super::{Result, Session, bad, check_switches, edit, is_reading_saved_step, number_or, str_param, switch_or, text_param};
use super::brush_sizes::{BrushSizes, BrushTiles, RenderedBrushes, holds_rendered};
use super::clip_region::{ClipRegion, ClipWork};
use super::crop::{crop_of, unclipped_crop_of};
use super::encode::{encode_native_to, with_single_artboard, writes_native};
use super::export_names::{check_encoded_reply, check_reply};
use super::unseen_faces::without_unseen_faces;
use super::{
    ARTBOARD_PARAMS, Encoded, Format, check_images_in, check_linked_scripts, default_name, encode_with_warnings_and_base, merge, with_black_output,
    writable, write_encoded, write_kept_or_return,
};

/// The keys the export commands take for every format, beside the path, the format and the
/// options `document.formats` lists for each: `richBlack` is Appearance of Black's setting for a
/// raster export, and `params` an exporter plug-in's own.
pub(crate) const EXPORT_PARAMS: [&str; 4] = ["includeArtboardFill", "selectedOnly", "richBlack", "params"];

/// A note for each option in `p` that some format takes but the file an export of `cmd` writes in
/// `f` doesn't read (`{format: pdf, quality: 80}`), in the wording of a save's note. An exporter
/// plug-in's format gets none. The notes cover the formats' options only: a key of the command's
/// own ([`EXPORT_PARAMS`]) and an artboard choice that a selection export leaves out get none.
pub fn unused_option_notes(cmd: &str, f: &Format, p: &Value) -> Vec<String> {
    let Some(given) = p.as_object() else { return Vec::new() };
    if vectorcraft_plugins::export::by_format(f.id).is_some() {
        return Vec::new();
    }
    let listed = |k: &str| super::FORMATS.iter().filter(|f| f.write).flat_map(|f| f.options).any(|o| o.name == k);
    let written = super::save::written_as(cmd, f, p);
    let legacy = super::save::legacy_file(cmd, f, p);
    given
        .iter()
        .filter(|(k, v)| !v.is_null() && !EXPORT_PARAMS.contains(&k.as_str()) && listed(k) && !export_reads(f, legacy, k))
        .map(|(k, _)| super::save::unused_option_note(k, &written))
        .collect()
}

/// Does the file an export writes in `f` read option `key`, `legacy` when it is a legacy `.ai`
/// file? As a save's file does ([`super::save::file_reads`]), except that an export writes one
/// file: only a save writes each artboard to a file of its own, and a native file's `range` names
/// those files.
pub(super) fn export_reads(f: &Format, legacy: bool, key: &str) -> bool {
    match (f.id, key) {
        ("vectorcraft" | "template" | "ai", "separateArtboards") | ("vectorcraft" | "template", "range") => false,
        _ => super::save::file_reads(f, legacy, key),
    }
}

/// Adds `name`, the file name an export without a path takes, to the encoder's parameters `q` when a
/// plug-in writes `f`: an exporter is told the name of the file it writes.
fn name_for_exporter(f: &Format, q: &mut Value, name: &str) {
    if vectorcraft_plugins::export::by_format(f.id).is_some()
        && let Some(o) = q.as_object_mut()
    {
        o.insert("_fileName".into(), json!(name));
    }
}

/// Names an export reply, preserving the file stem already assigned by `source`.
fn export_reply_name(st: &DocState, doc: &Document, ext: &str) -> String {
    let stem = if doc.title == st.doc.title { st.title_file_stem() } else { doc.title.clone() };
    default_name(&stem, ext)
}

pub(super) fn serialize(s: &mut Session, p: &Value) -> Result<Value> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let f = writable("document.serialize", Some(text_param(p, "format", "document.serialize")?.unwrap_or("vectorcraft")), None)?;
    let unused = unused_option_notes("document.serialize", f, p);
    let expanded = expand_export_presets(s, "document.serialize", f, p)?;
    let p = with_black_output(s, "document.serialize", &expanded)?;
    check_linked_scripts("document.serialize", f.id, s.doc()?, &p)?;
    let (doc, display_doc_title) = source(s, f, &p, "document.serialize")?;
    let doc = &*doc;
    let mut q = p.clone();
    if f.id == "pdf"
        && let Some(o) = q.as_object_mut()
    {
        o.insert("_displayDocTitle".into(), json!(display_doc_title));
    }
    let name = export_reply_name(s.doc()?, doc, f.extensions[0]);
    name_for_exporter(f, &mut q, &name);
    let mut enc = super::encode::encode_all_with_base(doc, f.id, &q, crate::cmd::links::LinkBase::of(s.doc()?))?;
    enc.add_setting_notes(unused);
    if f.raster {
        check_encoded_reply(&enc)?;
    }
    let files = enc.named(doc, &name);
    let (main, linked) = files.split_at(enc.files.len());
    // Text formats come back as text; an SVG in UTF-16 or ISO 8859-1 also as its bytes.
    let data = |bytes: &[u8]| match f.id {
        "svg" => {
            let text = vectorcraft_svg::text_of(bytes).unwrap_or_else(|_| String::from_utf8_lossy(bytes));
            let mut v = json!({ "text": text });
            if text.as_bytes() != bytes {
                v["dataBase64"] = json!(vectorcraft_format::base64_encode(bytes));
            }
            v
        }
        _ => json!({ "dataBase64": vectorcraft_format::base64_encode(bytes) }),
    };
    let mut out = merge(data(main.first().map_or(&[][..], |m| &m.1)), json!({ "warnings": enc.notes() }));
    if main.len() > 1 {
        out["files"] = main.iter().map(|(name, bytes)| merge(json!({ "name": name }), data(bytes))).collect();
    }
    if !linked.is_empty() {
        out["linked"] = linked.iter().map(|(name, bytes)| json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })).collect();
    }
    Ok(out)
}

/// The id of the format that export command `cmd`, which writes only `default` and the formats
/// `others`, writes for the `format` in `p` (an id or extension, as [`super::format`] reads it):
/// `default` when it is left out. A format the command does not write is an error, except in a
/// saved step, which writes `default` as it did when it was recorded, or DWG when `others` has it
/// and `format` is `dws`, which is read as `dwg`.
pub(super) fn own_format(cmd: &str, p: &Value, default: &'static str, others: &[&'static str]) -> Result<&'static str> {
    let ids = || std::iter::once(default).chain(others.iter().copied());
    let own = |f: &Format| ids().find(|id| *id == f.id);
    if is_reading_saved_step() {
        return Ok(str_param(p, "format").and_then(super::format).and_then(own).unwrap_or(default));
    }
    let Some(asked) = text_param(p, "format", cmd)? else { return Ok(default) };
    let f = writable(cmd, Some(asked), None)?;
    own(f).ok_or_else(|| bad(cmd, format!("`format` must be {} here, not `{asked}`", ids().collect::<Vec<_>>().join(" or "))))
}

pub(super) fn export(s: &mut Session, p: &Value) -> Result<Value> {
    super::over_own_file_at(s, p, |s| export_document(s, p))
}

/// [`export`] while the document's own file is compared before it is replaced.
fn export_document(s: &mut Session, p: &Value) -> Result<Value> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let path = text_param(p, "path", "document.export")?;
    // The document's own file, and the files that reading left things out of: the files named after
    // the artboards, the linked images and the image maps written beside `path` may be one too.
    let lossy = if path.is_some() { super::lossy_source(s.doc()?, p) } else { None };
    if let (Some(path), Some(source)) = (path, &lossy) {
        // A link to the document's own file is checked with the files that are written: an export
        // with a file per artboard doesn't write `path` itself.
        super::check_losses_kept(source, [path], "document.export")?;
    }
    let f = writable("document.export", text_param(p, "format", "document.export")?, path)?;
    let lossy = lossy.map(|source| source.writing(Some(f.id)));
    let unused = unused_option_notes("document.export", f, p);
    let expanded = expand_export_presets(s, "document.export", f, p)?;
    let p = with_black_output(s, "document.export", &expanded)?;
    check_linked_scripts("document.export", f.id, s.doc()?, &p)?;
    let (doc, display_doc_title) = source(s, f, &p, "document.export")?;
    let doc = &*doc;
    let mut q = p.clone();
    if f.id == "pdf"
        && let Some(o) = q.as_object_mut()
    {
        o.insert("_displayDocTitle".into(), json!(display_doc_title));
    }
    if let Some(path) = path.filter(|_| writes_native(f)) {
        let (mut enc, bytes) = write_native(path, doc, f, &q, LinkBase::of(s.doc()?), lossy.as_ref().map(|source| (source, "document.export")))?;
        enc.add_setting_notes(unused);
        return Ok(json!({ "path": path, "bytes": bytes, "format": f.id, "warnings": enc.notes() }));
    }
    // The files per artboard and the linked images get their names from the encoder.
    super::will_write_beside(path);
    let name = export_reply_name(s.doc()?, doc, f.extensions[0]);
    name_for_exporter(f, &mut q, &name);
    let mut enc = super::encode::encode_all_with_base(doc, f.id, &q, crate::cmd::links::LinkBase::of(s.doc()?))?;
    enc.add_setting_notes(unused);
    if path.is_none() && f.raster {
        check_encoded_reply(&enc)?;
    }
    let lossy = lossy.as_ref().map(|source| (source, "document.export"));
    write_encoded(path, &name, doc, &enc, json!({ "format": f.id, "warnings": enc.notes() }), lossy)
}

/// Writes `doc` to `path` in the native format `f` ([`writes_native`]) as it is encoded, so the file
/// is never held whole in memory → the notes, without the file, and its size. The file at `path`
/// stays as it was when the encoder fails, when the work is canceled, and when `path` leads to the
/// file of `lossy` (as in [`super::access::write_export_file`]) as the writing starts or once the
/// document is encoded. The document's links are looked for from `base`.
fn write_native(
    path: &str,
    doc: &Document,
    f: &Format,
    p: &Value,
    base: LinkBase<'_>,
    lossy: Option<(&super::LossySource, &str)>,
) -> Result<(Encoded, u64)> {
    let check = || lossy.map_or(Ok(()), |(source, cmd)| super::check_files_not_lossy_overwrite(source, [path], cmd));
    write_native_with(path, &mut |path, fill| super::write_file_with(path, fill), doc, f, p, base, &check)
}

/// Writes `doc` through `stream` into the file at `path` in the native format `f`
/// ([`writes_native`]), with the options [`super::encode_all`] takes, as it is encoded, so the file is
/// never held whole in memory → the notes, without the file, and its size. The document's links are
/// looked for from `base`. `check` runs as the writing starts and once the document is encoded. When
/// it fails, when the encoder fails and when the work is canceled, the filler fails, so `stream`
/// keeps the file at `path` as it was.
/// The first refusal from `check` keeps its error type, and retries give [`crate::EngineError::Other`] with the same text.
pub fn write_native_with(
    path: &str,
    stream: super::StreamWrite,
    doc: &Document,
    f: &Format,
    p: &Value,
    base: LinkBase<'_>,
    check: &dyn Fn() -> Result<()>,
) -> Result<(Encoded, u64)> {
    let mut refusal: Option<String> = None;
    let mut check = || {
        if let Some(message) = &refusal {
            return Err(crate::EngineError::Other(message.clone()));
        }
        check().inspect_err(|e| refusal = Some(e.to_string()))
    };
    super::save::stream_file(path, stream, |w| {
        // The writer has just followed the links of `path`: it replaces the file they lead to now.
        check()?;
        let enc = encode_native_to(doc, f, p, base, w)?;
        // Checked with every byte written, the buffered ones too.
        w.flush().map_err(|e| crate::EngineError::Other(e.to_string()))?;
        check()?;
        Ok(enc)
    })
}

/// Writes `doc` into `w` in the native format `f` ([`writes_native`]), with the options
/// [`super::encode_all`] takes, as it is encoded → the notes, without the file, and its size.
/// The document's links are looked for from `base`. Unsupported formats are refused before writing.
/// Other errors can leave part of a file in `w`.
pub fn encode_native_into(w: &mut dyn std::io::Write, doc: &Document, f: &Format, p: &Value, base: LinkBase<'_>) -> Result<(Encoded, u64)> {
    super::save::stream_to(w, |w| encode_native_to(doc, f, p, base, w))
}

/// Prepares the document to export in format `f` (see [`export_source`]). For TXT,
/// `selectionOnly: true` uses the selected artwork's text. A `.ai` or `.ait` file uses the view's
/// active artboard ([`DocState::active_artboard`]), as a save does. The open document is unchanged.
pub fn export_doc<'a>(st: &'a DocState, f: &Format, p: &Value, cmd: &str) -> Result<Cow<'a, Document>> {
    check_switches(p, &["selectedOnly"], cmd)?;
    if f.id == "eps" && switch_or(p, "selectedOnly", false, cmd)? {
        super::eps::check_scoped_export(p, cmd)?;
    }
    if switch_or(p, "selectionOnly", false, cmd)? && f.id == "txt" {
        return selection_doc(st, cmd, f.id).map(|(doc, _)| Cow::Owned(doc));
    }
    let mut doc = export_source(st, p)?;
    if let Some(id) = super::save::moved_active_artboard(st, &doc, f) {
        doc.to_mut().opened_artboard = Some(id);
    }
    Ok(doc)
}

/// The document an export of `st` writes: the whole document, or with `selectedOnly` just the
/// selected objects, each in its layers and groups (a clipping group keeps its clipping path), and
/// the resources they use ([`cut_to_layers`]).
pub fn export_source<'a>(st: &'a DocState, p: &Value) -> Result<Cow<'a, Document>> {
    if !switch_or(p, "selectedOnly", false, "document.export")? {
        return Ok(Cow::Borrowed(&*st.doc));
    }
    let keep: HashSet<NodeId> = edit::roots_in_paint_order(&st.doc, &st.selection.objects).into_iter().collect();
    if keep.is_empty() {
        return Err(bad("document.export", "select something to export (or turn off selectedOnly)"));
    }
    Ok(Cow::Owned(cut_to_layers(&st.doc, enclosed(&st.doc, &keep, false))))
}

/// The layers of `doc` with only the objects in `keep` (whole, with everything inside them), each
/// in the layers, groups and compound paths that hold it. Those keep what they apply to the object
/// on the canvas: their clipping paths, opacity masks, effects, opacity and blend modes. An object
/// of a blend, envelope, repeat or intertwine goes in on its own, without the art made from it. With
/// `shown`, the layers and groups that hold the objects are visible, and those layers print and are
/// not template layers.
pub(super) fn enclosed(doc: &Document, keep: &HashSet<NodeId>, shown: bool) -> Vec<Arc<Node>> {
    let holders: HashSet<NodeId> = keep.iter().filter_map(|id| doc.ancestry(*id)).flatten().filter(|id| !keep.contains(id)).collect();
    let mut out = vec![];
    for l in &doc.layers {
        selected_part(l, keep, &holders, shown, &mut out);
    }
    out
}

/// The parts of `n` in `keep` (whole, with everything inside them), added to `out`: `n` itself, or
/// `n` with only those parts when it is one of their `holders`, made visible, printable and not a
/// template with `shown`.
fn selected_part(n: &Arc<Node>, keep: &HashSet<NodeId>, holders: &HashSet<NodeId>, shown: bool, out: &mut Vec<Arc<Node>>) {
    if keep.contains(&n.id) {
        out.push(n.clone());
        return;
    }
    let Some(children) = n.children().filter(|_| holders.contains(&n.id)) else { return };
    let mut kept = vec![];
    for c in children {
        selected_part(c, keep, holders, shown, &mut kept);
    }
    if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. }) {
        out.extend(kept);
        return;
    }
    if kept.is_empty() {
        return;
    }
    out.push(Arc::new(holder_part(n, kept, shown)));
}

/// A copy of layer, group or compound path `n` with only the members in `kept`, and its
/// [`source_member`]; made visible, printable and not a template with `shown`.
fn holder_part(n: &Node, mut kept: Vec<Arc<Node>>, shown: bool) -> Node {
    if let Some(source) = source_member(n).filter(|source| !kept.iter().any(|k| k.id == source.id)) {
        kept.insert(0, source.clone());
    }
    let mut part = Node::clone(n);
    if let Some(ch) = part.children_mut() {
        *ch = kept;
    }
    if shown {
        show_holder(&mut part);
    }
    part
}

/// The member that a part of `n` keeps with any other: the clipping path of a clipping group or
/// layer, and the source art of a Shaper group, its first member, which draws nothing.
fn source_member(n: &Node) -> Option<&Arc<Node>> {
    n.clipping_path().or_else(|| n.children().filter(|_| n.extras().shaper.is_some())?.first())
}

/// Make `n` visible, printable and not a template.
fn show_holder(n: &mut Node) {
    n.visible = true;
    if let NodeKind::Layer { template, printable, .. } = &mut n.kind {
        *template = false;
        *printable = true;
    }
}

/// `doc` with only the art over `rect` (an artboard): objects whose visual bounds miss it are left
/// out, at any depth of layers, sublayers and groups that don't clip, unless what the renderer
/// draws for them, their effects included ([`vectorcraft_render::effect_bounds`]), reaches it.
/// Objects that reach it stay whole (the file's bounds clip them), as DXF's crop leaves them.
/// Both boxes grow by the room brush art can paint past the brushed strokes of the object and of
/// the objects in it ([`vectorcraft_brush::reach_within`]: a clipping group or layer by its clipping
/// path's, a compound path by its own strokes'), so a brushed path just off `rect` stays when its
/// brush art reaches it. Symbol instances are measured by their art, and the box of one whose art
/// holds brushed strokes grows by as far as their brush art can paint
/// ([`SymbolBoxes::with_brush_art`]). An object that
/// holds a symbol instance also stays when what the canvas paints for it reaches `rect`
/// ([`vectorcraft_render::painted_bounds`]: the effects in the symbols' art and its own effects). A
/// clipping layer keeps every object, its clipping path among them. An artboard's file then holds
/// its own art, not a whole document of artboards. `renderer` measures the 3D art, and keeps it for
/// the next artboard of the same document.
pub(super) fn art_over(doc: &Document, rect: craft_geom::Rect, renderer: &mut vectorcraft_render::Renderer) -> Document {
    art_over_regions(doc, &[rect], renderer, ArtboardCrop::Artwork)
}

/// The source artwork over any of the selected SVG artboards.
pub(super) fn art_over_any(doc: &Document, regions: &[craft_geom::Rect]) -> Document {
    art_over_regions(doc, regions, &mut vectorcraft_render::Renderer::new(), ArtboardCrop::Artwork)
}

/// The source artwork whose prepared raster effects can reach any selected region.
/// An empty region list includes the whole document.
pub(super) fn raster_art_over_any<'a>(doc: &'a Document, regions: &[craft_geom::Rect]) -> Cow<'a, Document> {
    if regions.is_empty() {
        return Cow::Borrowed(doc);
    }
    let crop = ArtboardCrop::BeforeRasterEffects { raster_symbols: crate::cmd::rasterfx::has_raster_symbols(doc) };
    Cow::Owned(art_over_regions(doc, regions, &mut vectorcraft_render::Renderer::new(), crop))
}

/// Which hidden objects the exported artwork can contain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HiddenArtwork {
    /// Hidden objects are left out.
    Omitted,
    /// PDF writes the hidden layers of the document and leaves out other hidden objects, among them the
    /// hidden layers in symbols, patterns and placed files.
    PdfLayers,
    /// DXF and DWG write the hidden layers of the document and those in symbols, and leave out other
    /// hidden objects.
    Layers,
    /// Every hidden object is written.
    Included,
}

impl HiddenArtwork {
    /// Does the file hold `n`, a hidden object?
    pub(crate) fn holds(self, n: &Node) -> bool {
        match self {
            Self::Omitted => false,
            Self::PdfLayers | Self::Layers => matches!(n.kind, NodeKind::Layer { .. }),
            Self::Included => true,
        }
    }

    /// The hidden objects that the file holds in the art of symbols, patterns and placed files. A PDF makes
    /// layers of those of the document alone, and leaves out hidden layers elsewhere.
    pub(crate) fn in_resources(self) -> Self {
        if self == Self::PdfLayers { Self::Omitted } else { self }
    }
}

/// Only the ordinary groups and layers whose artwork can appear in the file supply resource
/// references. Other containers keep their construction inputs, including a clip or trace source.
fn resource_reference_art(node: &Arc<Node>, hidden: HiddenArtwork) -> Option<Arc<Node>> {
    if !node.visible && !hidden.holds(node) {
        return None;
    }
    if hidden == HiddenArtwork::Included || !matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        return Some(node.clone());
    }
    let children = node.children()?;
    let clip = node.clipping_path_index();
    let source = !node.clips() && node.editing_children().len() < children.len();
    let kept: Vec<_> = children
        .iter()
        .enumerate()
        .filter_map(|(i, child)| if clip == Some(i) || (source && i == 0) { Some(child.clone()) } else { resource_reference_art(child, hidden) })
        .collect();
    if kept.len() == children.len() && kept.iter().zip(children).all(|(a, b)| Arc::ptr_eq(a, b)) {
        return Some(node.clone());
    }
    let mut copy = Node::clone(node);
    *copy.children_mut()? = kept;
    Some(Arc::new(copy))
}

/// `node` with an empty hidden group in place of each hidden clipping path in its ordinary groups and
/// layers. Such a path clips and draws nothing. `None` when it holds none.
fn without_hidden_clips(node: &Node) -> Option<Node> {
    if !matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        return None;
    }
    let clip = node.clipping_path().filter(|clip| !clip.visible).and(node.clipping_path_index());
    let mut out: Option<Node> = None;
    for (i, child) in node.children()?.iter().enumerate() {
        let changed = if clip == Some(i) {
            let mut empty = Node::group(child.id, vec![]);
            empty.visible = false;
            Some(empty)
        } else {
            without_hidden_clips(child)
        };
        if let Some(changed) = changed
            && let Some(slot) = out.get_or_insert_with(|| node.clone()).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = Arc::new(changed);
        }
    }
    out
}

/// [`resource_reference_art`] without the disabled opacity masks and the hidden clipping paths in it,
/// and without the hidden objects in the art of the other masks. The root of a mask's art shows also
/// when it is hidden.
pub(super) fn shown_node(node: &Arc<Node>, hidden: HiddenArtwork) -> Option<Arc<Node>> {
    shown_node_with_masks(node, hidden, &mut ChangedMasks::default())
}

/// [`shown_node`] for one of several objects. Objects that share the art of a mask still share it in the
/// results, which `masks` keeps for all of them.
fn shown_node_with_masks(node: &Arc<Node>, hidden: HiddenArtwork, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    fn show_masks(n: &Node, masks: &mut ChangedMasks) -> Option<Node> {
        let mut out = None;
        if let Some(mask) = &n.extras().mask {
            let mut copy = n.clone();
            if mask.disabled {
                copy.extras_mut().mask = None;
            } else if let Some(art) = masks.changed(&mask.art, |art, masks| {
                shown_node_with_masks(&vectorcraft_doc::symbol_overrides::root_shown(art), HiddenArtwork::Omitted, masks)
            }) && let Some(mask) = copy.extras_mut().mask.as_mut()
            {
                mask.art = art;
            }
            out = Some(copy);
        }
        for (i, child) in n.children().into_iter().flatten().enumerate() {
            if let Some(changed) = show_masks(child, masks)
                && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i))
            {
                *slot = Arc::new(changed);
            }
        }
        out
    }
    let mut shown = resource_reference_art(node, hidden)?;
    if hidden != HiddenArtwork::Included
        && let Some(changed) = without_hidden_clips(&shown)
    {
        shown = Arc::new(changed);
    }
    if let Some(changed) = show_masks(&shown, masks) {
        shown = Arc::new(changed);
    }
    Some(shown)
}

/// `doc` with the art over `regions` that `hidden` lets the file hold. An empty region list includes
/// the whole document. Visible clipping paths stay with their groups, and disabled opacity masks come off.
/// The symbols and patterns keep the art that the file can show.
pub(crate) fn shown_art(doc: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork) -> Document {
    shown_art_in(doc, regions, hidden, false)
}

/// [`shown_art`], where `masked` says whether the file draws opacity masks. Then the art leaves out the objects
/// that a mask hides in all of `regions`.
pub(super) fn shown_art_in(doc: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork, masked: bool) -> Document {
    shown_art_cropped(doc, regions, hidden, ArtboardCrop::Shown { masked, elsewhere: MembersElsewhere::Whole })
}

/// [`shown_art`] with the art over `regions` that `crop` keeps.
fn shown_art_cropped(doc: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork, crop: ArtboardCrop) -> Document {
    let mut masks = ChangedMasks::default();
    let shown = |art: &[Arc<Node>], masks: &mut ChangedMasks| -> Vec<Arc<Node>> {
        art.iter().filter_map(|n| shown_node_with_masks(n, hidden, masks)).collect()
    };
    let mut out = if regions.is_empty() { doc.clone() } else { art_over_regions(doc, regions, &mut vectorcraft_render::Renderer::new(), crop) };
    out.layers = shown(&out.layers, &mut masks);
    for symbol in &mut out.symbols {
        if let Some(art) = shown_node_with_masks(&vectorcraft_doc::symbol_overrides::root_shown(&symbol.art), hidden, &mut masks) {
            symbol.art = art;
        }
    }
    for pattern in &mut out.patterns {
        pattern.art = shown(&pattern.art, &mut masks);
    }
    out
}

/// The symbols that the 3D effects of `n` that draw map onto its surfaces.
fn mapped_symbols(n: &Node) -> Vec<String> {
    use vectorcraft_render::effects::appearance_graphic_symbols;

    if appearance_graphic_symbols(&n.appearance).is_empty() {
        return vec![];
    }
    let mut drawn = n.appearance.clone();
    drawn.items.retain(AppearanceItem::visible);
    drawn.effects.retain(|e| e.visible);
    drawn.items.iter_mut().for_each(|item| item.effects_mut().retain(|e| e.visible));
    appearance_graphic_symbols(&drawn)
}

/// The ids of the objects in the layers of `doc`, those in opacity masks included.
pub(crate) fn ids_with_masks(doc: &Document) -> HashSet<NodeId> {
    let (mut ids, mut masks) = (HashSet::new(), HashSet::new());
    for layer in &doc.layers {
        vectorcraft_doc::swatches::walk_with_masks_once(layer, &mut masks, &mut |n| {
            ids.insert(n.id);
        });
    }
    ids
}

/// The ids of the objects that can draw in the layers of `doc`.
pub(crate) fn drawn_ids(doc: &Document) -> HashSet<NodeId> {
    let (mut ids, mut masks) = (HashSet::new(), HashSet::new());
    for layer in &doc.layers {
        walk_drawn(layer, (false, Around::default()), &mut masks, &mut |n, _| {
            ids.insert(n.id);
        });
    }
    ids
}

/// What the objects around an object can change in how it is drawn ([`walk_drawn`]).
#[derive(Clone, Copy, Default)]
pub(super) struct Around {
    /// It is in a blend with steps, or is one. The steps can show a member that is hidden or at 0% opacity.
    pub(super) blend: bool,
    /// It can be drawn with another path or at another size than its own.
    pub(super) resized: bool,
}

/// Whether `n` can draw its members with other paths or at another size than their own: a blend with steps, an envelope,
/// a Repeater, and every object with geometry effects.
fn resizes_members(n: &Node) -> bool {
    let live = match &n.kind {
        NodeKind::Blend { children, .. } => children.len() > 1,
        NodeKind::Envelope { .. } => true,
        NodeKind::Repeat(repeat) => matches!(repeat.kind, vectorcraft_doc::RepeatKind::Repeater(_)),
        _ => false,
    };
    live || vectorcraft_render::effects::has_geometry(&n.appearance.effects)
}

/// The art of the opacity masks that a walk has visited, by address, each with [`Around::resized`] of that visit.
pub(super) type SeenMasks = HashSet<(*const Node, bool)>;

/// Visit objects that can draw, including blend members and the roots of enabled masks. `root` is whether `n` is the
/// root of a mask or a symbol, and `around` is what the objects around `n` can change. The art of a mask that objects
/// share is visited once where it can be resized and once where it can't. `masks` holds those visited, for one walk over
/// trees that all stay in memory.
pub(super) fn walk_drawn<'n>(n: &'n Node, (root, around): (bool, Around), masks: &mut SeenMasks, visit: &mut impl FnMut(&'n Node, Around)) {
    if n.is_ruler_guide() || (!root && !around.blend && n.opacity <= 0.0) {
        return;
    }
    let blend = vectorcraft_doc::live::shows_hidden_members(n, around.blend);
    visit(n, Around { blend: around.blend || blend, resized: around.resized || blend });
    if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled)
        && masks.insert((Arc::as_ptr(&mask.art), around.resized))
    {
        walk_drawn(&mask.art, (true, Around { blend: false, ..around }), masks, visit);
    }
    let members = Around { blend, resized: around.resized || resizes_members(n) };
    for child in n.children().into_iter().flatten() {
        walk_drawn(child, (false, members), masks, visit);
    }
}

/// Symbols made of the art that each symbol instance with appearance changes of its own draws, for
/// [`drawn_definitions`] to look at in place of the art of the instance's symbol.
struct OverriddenArt {
    /// The art of the document's symbols by name, and how many objects it holds.
    symbols: HashMap<String, (Arc<Node>, usize)>,
    /// The symbols ready to add to the drawing.
    pending: Vec<Symbol>,
    /// The document's symbol name for each symbol made.
    original_names: HashMap<String, String>,
    /// The symbols (`false`) and patterns (`true`) whose own art has been looked at.
    done: HashSet<(bool, String)>,
    /// How many more objects the symbols made may hold together.
    room: usize,
    /// The art of the opacity masks looked at, with its instances of the symbols made.
    masks: ChangedMasks,
}

impl OverriddenArt {
    /// How many objects the symbols made hold at most.
    const MOST_NODES: usize = 200_000;

    fn new(doc: &Document) -> Self {
        let mut symbols = HashMap::new();
        for symbol in &doc.symbols {
            symbols.entry(symbol.name.clone()).or_insert_with(|| (symbol.art.clone(), symbol.art.count_with_masks()));
        }
        Self {
            symbols,
            pending: vec![],
            original_names: HashMap::new(),
            done: HashSet::new(),
            room: Self::MOST_NODES,
            masks: ChangedMasks::default(),
        }
    }

    /// `n` with each drawn instance that changes its symbol's art as an instance of a symbol made of
    /// the changed art. An instance past the limit stays as it is. Objects that share an opacity mask share
    /// its changed art, which `masks` keeps. `None` when nothing in `n` changes.
    fn apart(&mut self, n: &Node, (root, in_blend): (bool, bool), masks: &mut ChangedMasks) -> Option<Node> {
        if n.is_ruler_guide() || (!root && !in_blend && (!n.visible || n.opacity <= 0.0)) {
            return None;
        }
        let members = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
        let mut out = self.instance_apart(n);
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled)
            && let Some(art) = masks.changed(&mask.art, |art, masks| self.apart(art, (true, false), masks).map(Arc::new))
            && let Some(mask) = out.get_or_insert_with(|| n.clone()).extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        for (i, child) in n.children().into_iter().flatten().enumerate() {
            if let Some(changed) = self.apart(child, (false, members), masks)
                && let Some(child) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|c| c.get_mut(i))
            {
                *child = Arc::new(changed);
            }
        }
        out
    }

    fn instance_apart(&mut self, n: &Node) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
        if n.extras().symbol_overrides.is_empty() {
            return None;
        }
        let (art, count) = self.symbols.get(symbol)?;
        self.room = self.room.checked_sub(count + 1)?;
        let art = Arc::new(vectorcraft_render::instance_art(art, n));
        let mut name = format!("\0{}", self.original_names.len());
        while self.symbols.contains_key(&name) {
            name.insert(0, '\0');
        }
        let mut out = n.clone();
        out.extras_mut().symbol_overrides.clear();
        if let NodeKind::SymbolInstance { symbol, .. } = &mut out.kind {
            symbol.clone_from(&name);
        }
        self.original_names.insert(name.clone(), symbol.clone());
        self.pending.push(Symbol { name, art, dynamic: false });
        Some(out)
    }

    /// [`Self::apart`] of each of `art`, in place.
    fn all_apart<'a>(&mut self, art: impl IntoIterator<Item = &'a mut Arc<Node>>, root: bool) {
        let mut masks = std::mem::take(&mut self.masks);
        for n in art {
            if let Some(changed) = self.apart(n, (root, false), &mut masks) {
                *n = Arc::new(changed);
            }
        }
        self.masks = masks;
    }

    /// [`Self::apart`] of the art of the symbols and patterns of `drawn` in `found`, each of them once.
    /// Were symbols made for it?
    fn found_apart(&mut self, drawn: &mut Document, found: &HashSet<(bool, String)>) -> bool {
        for symbol in &mut drawn.symbols {
            let key = (false, symbol.name.clone());
            if found.contains(&key) && self.done.insert(key) {
                self.all_apart([&mut symbol.art], true);
            }
        }
        for pattern in &mut drawn.patterns {
            let key = (true, pattern.name.clone());
            if found.contains(&key) && self.done.insert(key) {
                self.all_apart(&mut pattern.art, false);
            }
        }
        !self.pending.is_empty()
    }

    /// The symbols made since this was last called.
    fn take_made(&mut self) -> Vec<Symbol> {
        std::mem::take(&mut self.pending)
    }

    /// `used` with the document's symbols in place of the ones made of them.
    fn names(&self, used: HashSet<(bool, String)>) -> HashSet<(bool, String)> {
        used.into_iter()
            .map(|(pattern, name)| match self.original_names.get(&name) {
                Some(original) if !pattern => (false, original.clone()),
                _ => (pattern, name),
            })
            .collect()
    }
}

/// The symbols (`false`) and patterns (`true`), by name, that the layers of `art` draw
/// ([`vectorcraft_render::effects::drawn_definitions`]): also through one another, in the art of the
/// files placed there and of the brushes that strokes there draw with, and on the surfaces that 3D
/// effects map symbols onto. A symbol instance with appearance changes of its own draws the changed
/// art, so a pattern that each instance of a symbol replaces does not count ([`OverriddenArt`]). With
/// them, the keys of the placed files that all of this art shows.
pub(crate) fn drawn_definitions(art: &Document) -> (HashSet<(bool, String)>, HashSet<String>) {
    let drawn = drawn_resources(art, true, None);
    (drawn.names, drawn.files)
}

/// What the layers of a document draw ([`drawn_resources`]).
struct DrawnResources {
    /// The symbols (`false`) and patterns (`true`), by name.
    names: HashSet<(bool, String)>,
    /// The keys of the placed files.
    files: HashSet<String>,
    /// The art of the brushes: the art of each scatter and art brush and each tile of a pattern brush that a stroke
    /// draws with, without the hidden objects in it ([`BrushTiles::into_art`]).
    brushes: Vec<Arc<Node>>,
}

/// The art `tile` of a brush as the strokes of `doc` draw it: with plain strokes in place of brushed ones, and without
/// the symbol instances and pattern paints whose own art has a brushed stroke. `None` when that leaves nothing.
pub(super) fn piece_art(doc: &Document, tile: &Node) -> Option<Node> {
    let mut art = vectorcraft_brush::drawn_tile(doc, tile)?;
    vectorcraft_brush::colorize(&mut art, vectorcraft_brush::Colorization::None, &vectorcraft_doc::color::Paint::None);
    Some(art)
}

/// [`drawn_definitions`], with the art of the brushes that strokes draw with. Without `with_brushes` the strokes draw
/// with none. With `sizes` the art of a brush has the size at which the strokes draw it ([`BrushTiles`]).
fn drawn_resources<'a>(art: &'a Document, with_brushes: bool, sizes: Option<BrushSizes<'a>>) -> DrawnResources {
    /// The art of the symbols and patterns of `drawn` in `found` and not in `used`, and whether it is the
    /// root of a symbol. The first of a name is the one drawn.
    fn art_added(drawn: &Document, found: &HashSet<(bool, String)>, used: &HashSet<(bool, String)>) -> Vec<(Arc<Node>, bool)> {
        let mut seen = HashSet::new();
        let mut added = |key: (bool, String)| found.contains(&key) && !used.contains(&key) && seen.insert(key);
        let mut art = vec![];
        for symbol in &drawn.symbols {
            if added((false, symbol.name.clone())) {
                art.push((symbol.art.clone(), true));
            }
        }
        for pattern in &drawn.patterns {
            if added((true, pattern.name.clone())) {
                art.extend(pattern.art.iter().map(|n| (n.clone(), false)));
            }
        }
        art
    }

    let instance = |symbol| Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY }));
    let mut overridden = OverriddenArt::new(art);
    let mut drawn = art.clone();
    overridden.all_apart(&mut drawn.layers, false);
    // Every name in the stored brush library would count.
    drawn.unknown.remove(vectorcraft_brush::DOC_KEY);
    let mut tiles = BrushTiles::of(art, sizes);
    let (mut files, mut used) = (HashSet::new(), HashSet::new());
    let mut look: Vec<_> = drawn.layers.iter().cloned().map(|n| (n, false)).collect();
    // Each round looks at the art that the round before it found, the first one at the layers.
    let mut in_layers = true;
    while !look.is_empty() {
        let (mut held, mut masks): (Vec<Arc<Node>>, _) = (vec![], HashSet::new());
        for (part, root) in &look {
            walk_drawn(part, (*root, Around::default()), &mut masks, &mut |n, around| {
                held.extend(mapped_symbols(n).into_iter().map(instance));
                if let NodeKind::PlacedDocument(p) = &n.kind
                    && files.insert(p.key.clone())
                {
                    held.extend(art.placed_art_of(&p.key).and_then(|n| shown_node(&n, HiddenArtwork::Omitted)));
                }
                let type_path = if let NodeKind::Text(t) = &n.kind { t.type_path_appearance() } else { None };
                for item in n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items)) {
                    if with_brushes
                        && let AppearanceItem::Stroke(stroke) = item
                        && (around.blend || (stroke.visible && !stroke.paint.is_none() && (stroke.opacity > 0.0 || stroke.opacity.is_nan())))
                    {
                        held.extend(tiles.drawn_by(n, item, around, in_layers));
                    }
                }
            });
        }
        overridden.all_apart(&mut held, false);
        drawn.layers.extend(held.iter().cloned());
        let found = loop {
            drawn.symbols.extend(overridden.take_made());
            let found = vectorcraft_render::effects::drawn_definitions(&drawn, true);
            if !overridden.found_apart(&mut drawn, &found) {
                break found;
            }
        };
        look = held.into_iter().map(|n| (n, false)).collect();
        look.extend(art_added(&drawn, &found, &used));
        used = found;
        in_layers = false;
    }
    DrawnResources { names: overridden.names(used), files, brushes: tiles.into_art() }
}

/// `doc` without the symbols and patterns whose names nothing else in it holds: not its written artwork,
/// its other definitions and settings, or a symbol or pattern it keeps. A name counts wherever it
/// appears as a whole string value in the document's saved form, so instances, inline graphics, symbol
/// overrides, graphic styles and brushes all keep what they name. The name of a field, such as the
/// document's `title`, does not count, and neither does one in a disabled opacity mask. Pattern swatches are library
/// entries: the artwork which uses one already holds its pattern name. `None` when it keeps every one,
/// or when the document can't be written out to look.
pub(super) fn without_unused_resources(doc: &Document, hidden: HiddenArtwork) -> Option<Document> {
    if doc.symbols.is_empty() && doc.patterns.is_empty() {
        return None;
    }
    // Compact JSON puts a colon straight after the name of a field, and never after a value.
    let names = |text: &str, name: &str| {
        let quoted = serde_json::to_string(name).unwrap_or_default();
        text.match_indices(&quoted).any(|(at, found)| text.get(at + found.len()..).is_none_or(|rest| !rest.starts_with(':')))
    };
    let mut rest = doc.clone();
    rest.symbols = vec![];
    rest.patterns = vec![];
    // The references are looked for without the disabled masks, which draw nothing.
    let mut references = without_disabled_masks(doc).unwrap_or_else(|| doc.clone());
    let mut symbols: Vec<_> = std::mem::take(&mut references.symbols);
    let mut patterns: Vec<_> = std::mem::take(&mut references.patterns);
    // Pixels name no symbol or pattern.
    references.images.clear();
    references.layers = references.layers.iter().filter_map(|node| resource_reference_art(node, hidden)).collect();
    let is_not_pattern = |swatch: &vectorcraft_color::Swatch| !matches!(swatch.paint, vectorcraft_color::Paint::Pattern { .. });
    references.swatches.retain(is_not_pattern);
    for group in references.swatch_groups.iter_mut() {
        group.swatches.retain(is_not_pattern);
    }
    let mut text = serde_json::to_string(&references).ok()?;
    let mut kept = HashSet::new();
    // Each round looks for the names left in what the previous round kept.
    loop {
        let (named_symbols, other_symbols): (Vec<_>, Vec<_>) = symbols.into_iter().partition(|s| names(&text, &s.name));
        let (named_patterns, other_patterns): (Vec<_>, Vec<_>) = patterns.into_iter().partition(|p| names(&text, &p.name));
        (symbols, patterns) = (other_symbols, other_patterns);
        if named_symbols.is_empty() && named_patterns.is_empty() {
            break;
        }
        text = serde_json::to_string(&(&named_symbols, &named_patterns)).ok()?;
        kept.extend(named_symbols.iter().map(|s| (true, s.name.clone())).chain(named_patterns.iter().map(|p| (false, p.name.clone()))));
    }
    if symbols.is_empty() && patterns.is_empty() {
        return None;
    }
    rest.symbols = doc.symbols.iter().filter(|s| kept.contains(&(true, s.name.clone()))).cloned().collect();
    rest.patterns = doc.patterns.iter().filter(|p| kept.contains(&(false, p.name.clone()))).cloned().collect();
    Some(rest)
}

/// Replace clipping path `n` with a plain path of the region it clips to, which paints nothing and
/// names no other art. One that clips to nothing becomes an empty group with `n`'s mark, which hides
/// the clipped art too. A file that leaves out a hidden clipping path still clips by its outline.
pub(crate) fn keep_clip_outline(n: &mut Node) {
    let kind = match without_lobe_fallback(|| vectorcraft_render::effects::clip_outline(n)) {
        Some((outline, rule)) => {
            NodeKind::Path { path: craft_geom::PathData::from_bezpath(&outline), rule, live: None, clipping: true, guide: false }
        }
        None => NodeKind::Group { children: vec![], clip: false },
    };
    let mut kept = Node::new(n.id, kind);
    kept.visible = n.visible;
    if n.is_clipping_path() {
        kept.set_clipping_path(true);
    }
    *n = kept;
}

/// `doc` without the disabled opacity masks in its layers, symbols and patterns, which draw nothing.
/// `None` when it has none.
fn without_disabled_masks(doc: &Document) -> Option<Document> {
    fn has_any(n: &Node) -> bool {
        n.extras().mask.as_ref().is_some_and(|m| m.disabled || has_any(&m.art)) || n.children().is_some_and(|ch| ch.iter().any(|c| has_any(c)))
    }
    fn strip(n: &mut Arc<Node>) {
        if !has_any(n) {
            return;
        }
        let n = Arc::make_mut(n);
        if n.extras().mask.is_some() {
            let mask = &mut n.extras_mut().mask;
            mask.take_if(|m| m.disabled);
            if let Some(m) = mask {
                strip(&mut m.art);
            }
        }
        n.children_mut().into_iter().flatten().for_each(strip);
    }
    let parts = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    if !parts.into_iter().any(|n| has_any(n)) {
        return None;
    }
    let mut drawn = doc.clone();
    drawn.layers.iter_mut().for_each(strip);
    drawn.symbols.iter_mut().for_each(|s| strip(&mut s.art));
    drawn.patterns.iter_mut().flat_map(|p| &mut p.art).for_each(strip);
    Some(drawn)
}

/// The warning for white strokes left in halftone dots since the count was `before`, when the
/// artwork of `doc` over `regions`, with only the symbols and patterns that artwork uses, may hold a
/// live halftone that leaves them there. `hidden` says which hidden objects count. With no such
/// halftone, the count goes back to `before`, so a caller that reads it later gives no warning
/// either. An empty region list checks the whole document.
pub(crate) fn uncut_strokes_warning_over(doc: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork, before: u64) -> Option<&'static str> {
    use vectorcraft_render::addons::halftone::{art, restore_uncut_strokes, uncut_strokes};
    use vectorcraft_render::effects::addons::halftone::{HALFTONE, has_halftone};

    // `as_drawn` is the document when `n` is drawn as it is stored, so that its halftone can be made
    // again: symbols, tiles, the members of live objects and art under another effect are placed or
    // changed first. A member of a live object (`shown`) and a symbol's root can draw while hidden.
    fn may_leave_strokes(
        n: &Node,
        as_drawn: Option<&Document>,
        brushed: &dyn Fn(&AppearanceItem) -> bool,
        hidden: HiddenArtwork,
        shown: bool,
    ) -> bool {
        if !(n.visible || shown || hidden.holds(n)) {
            return false;
        }
        // Placed documents and type frames can bring in a halftone that is not looked for here. An
        // inline graphic draws a symbol, whose art is looked at with the other symbols.
        let brings_art = match &n.kind {
            NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.type_path_appearance().is_some(),
            _ => false,
        };
        let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
        let changed = effects.filter(|e| e.visible).any(|e| e.id != HALFTONE);
        let as_drawn = as_drawn.filter(|_| !changed);
        let leaves_strokes = || match as_drawn {
            Some(doc) if !matches!(n.kind, NodeKind::Text(_)) => {
                let count = uncut_strokes();
                let _ = art(doc, n);
                uncut_strokes() != count
            }
            _ => true,
        };
        if brings_art || n.appearance.items.iter().any(brushed) || has_halftone(n) && leaves_strokes() {
            return true;
        }
        let live = vectorcraft_doc::live::is_live(n);
        let as_drawn = as_drawn.filter(|_| !live);
        let within = |m: &Node| may_leave_strokes(m, as_drawn, brushed, hidden, live);
        n.children().is_some_and(|ch| ch.iter().any(|c| within(c))) || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && within(&m.art))
    }

    let warning = crate::cmd::rasterfx::uncut_strokes_warning(before)?;
    let mut artwork = raster_art_over_any(doc, regions);
    // A symbol or pattern that only disabled masks name is not drawn.
    if let Some(drawn) = without_disabled_masks(&artwork) {
        artwork = Cow::Owned(drawn);
    }
    let used = without_unused_resources(&artwork, hidden);
    let artwork = used.as_ref().unwrap_or(&*artwork);
    let tiles = artwork.patterns.iter().flat_map(|p| &p.art).map(|n| (n, false));
    let mut placed = artwork.symbols.iter().map(|s| (&s.art, true)).chain(tiles);
    // Whether a stroke's brush has art with a halftone, or with art of its own that can have one.
    let brushes = vectorcraft_brush::BrushLookup::default();
    let known = std::cell::RefCell::new(std::collections::HashMap::new());
    let brushed = |item: &AppearanceItem| {
        let AppearanceItem::Stroke(stroke) = item else { return false };
        let Some(brush) = brushes.stroke(doc, stroke).filter(|_| stroke.visible) else { return false };
        let nested = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
        // The lookup keeps each brush, so its address stands for it.
        let key = Arc::as_ptr(&brush);
        if let Some(held) = known.borrow().get(&key) {
            return *held;
        }
        let mut held = false;
        for part in brush.art() {
            part.walk(&mut |n| {
                let brings_art = matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) | NodeKind::Text(_));
                held |= brings_art || has_halftone(n) || n.extras().mask.is_some() || n.appearance.items.iter().any(nested);
            });
        }
        known.borrow_mut().insert(key, held);
        held
    };
    // Making the dots again reports nothing of its own.
    let in_layers = || artwork.layers.iter().any(|n| may_leave_strokes(n, Some(artwork), &brushed, hidden, false));
    let written = placed.any(|(n, shown)| may_leave_strokes(n, None, &brushed, hidden, shown))
        || without_lobe_fallback(|| vectorcraft_render::without_rasterize_band_fallbacks(in_layers));
    if !written {
        restore_uncut_strokes(before);
    }
    written.then_some(warning)
}

/// Whether the artwork of `doc` that reaches any of `regions`, with only the symbols and patterns that
/// artwork uses, holds a source of omitted blend steps in `lost`
/// ([`vectorcraft_render::effects::blends_left_out_since`]). A Repeat or an envelope can be the source
/// when its art contains a blend. An id with no source in `doc` counts wherever it is. A placed
/// document on those regions counts when `lost` has a blend without an id. A brush counts when its
/// art, or that of a brush in it, holds a source with an id in `lost`. An omission also counts when
/// another instance of a symbol on those regions lost steps, when the source is off those regions in
/// an object that reaches them, or when a symbol named by the artwork holds the source
/// ([`without_unused_resources`]).
/// `hidden` says which hidden objects count. An empty region list checks the whole document.
pub(crate) fn shows_blend_left_out(doc: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork, lost: &HashSet<NodeId>) -> bool {
    use vectorcraft_doc::swatches::walk_with_masks_once;

    let is_source = |n: &Node| match n.kind {
        NodeKind::Blend { .. } => true,
        NodeKind::Repeat(_) | NodeKind::Envelope { .. } => n.id != NodeId(0),
        _ => false,
    };
    let no_id = lost.contains(&NodeId(0));
    let mut unknown = lost.clone();
    unknown.remove(&NodeId(0));
    let parts = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    let mut masks = HashSet::new();
    for part in parts {
        walk_with_masks_once(part, &mut masks, &mut |n| {
            if is_source(n) {
                unknown.remove(&n.id);
            }
        });
    }
    if !unknown.is_empty() {
        return true;
    }
    let mut artwork = raster_art_over_any(doc, regions);
    // A symbol or pattern that only disabled masks name is not drawn.
    if let Some(drawn) = without_disabled_masks(&artwork) {
        artwork = Cow::Owned(drawn);
    }
    let used = without_unused_resources(&artwork, hidden);
    let artwork = used.as_ref().unwrap_or(&*artwork);
    let brushes = vectorcraft_brush::BrushLookup::default();
    // Each brush is checked once: one that holds a source in `lost` ends the search. `brushes` keeps them
    // all, so their addresses stay their own.
    let seen = RefCell::new(HashSet::new());
    let unseen_brush = |item: &AppearanceItem| {
        let AppearanceItem::Stroke(stroke) = item else { return None };
        let brush = brushes.stroke(doc, stroke).filter(|_| stroke.visible)?;
        seen.borrow_mut().insert(Arc::as_ptr(&brush)).then_some(brush)
    };
    // Whether the brush of the stroke `item`, or one that a shown stroke in its art has, holds one.
    let brushed = |item: &AppearanceItem| {
        let mut held = false;
        let mut left: Vec<_> = unseen_brush(item).into_iter().collect();
        while let Some(brush) = left.pop().filter(|_| !held) {
            for part in brush.art() {
                walk_with_masks_once(part, &mut HashSet::new(), &mut |n| {
                    held |= is_source(n) && lost.contains(&n.id);
                    left.extend(n.appearance.items.iter().filter_map(unseen_brush));
                });
            }
        }
        held
    };
    let holds_one = |art: &Node| {
        let mut held = false;
        walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
            let type_path = if let NodeKind::Text(t) = &n.kind { t.type_path_appearance() } else { None };
            held |= match n.kind {
                NodeKind::PlacedDocument(_) => no_id,
                _ => is_source(n) && lost.contains(&n.id),
            };
            held = held || n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items)).any(brushed);
        });
        held
    };
    artwork.layers.iter().filter_map(|n| resource_reference_art(n, hidden)).any(|n| holds_one(&n))
        || artwork.symbols.iter().any(|s| holds_one(&s.art))
        || artwork.patterns.iter().flat_map(|p| &p.art).any(|n| holds_one(n))
}

/// The art of a document that an exported file can hold besides its shown objects.
#[derive(Clone, Copy)]
pub(crate) struct HeldArt {
    /// The hidden objects.
    pub(crate) hidden: HiddenArtwork,
    /// The art of opacity masks.
    pub(crate) masks: bool,
    /// The art of pattern tiles.
    pub(crate) tiles: bool,
    /// Layers that do not print.
    pub(crate) non_printing: bool,
    /// Objects at 0% opacity.
    pub(crate) clear: bool,
    /// The hidden members of compound shapes, and of groups and layers whose Pathfinder effect gives the members
    /// other shapes. They count only where `hidden` includes them.
    pub(crate) replaced: bool,
    /// The art of brushes. A file that writes each stroke as a line leaves it out.
    pub(crate) brushes: bool,
    /// The art of the brushes of strokes at weight 0. A vector file writes it as at weight 1, and a picture leaves it
    /// out.
    pub(crate) weightless_brushes: bool,
}

impl Default for HeldArt {
    fn default() -> Self {
        Self::with_hidden(HiddenArtwork::Omitted)
    }
}

impl HeldArt {
    /// Opacity masks, pattern tiles, brushes, non-printing layers and the objects that `hidden` says. A file with every
    /// hidden object holds those at 0% opacity too.
    pub(crate) fn with_hidden(hidden: HiddenArtwork) -> Self {
        let clear = hidden == HiddenArtwork::Included;
        Self { hidden, masks: true, tiles: true, non_printing: true, clear, replaced: false, brushes: true, weightless_brushes: true }
    }

    /// What a picture shows.
    pub(crate) fn picture() -> Self {
        Self::default().in_picture()
    }

    /// The part of this that a picture shows.
    pub(super) fn in_picture(self) -> Self {
        Self { weightless_brushes: false, ..self }
    }

    /// Whether this is what a picture shows ([`Self::in_picture`]).
    fn is_picture(self) -> bool {
        !self.weightless_brushes
    }

    /// What the editing copy for other apps holds.
    pub(super) fn editing_copy() -> Self {
        Self { replaced: true, ..Self::with_hidden(HiddenArtwork::Included) }
    }

    /// The art to bake for a file that holds this.
    fn written_layers(self) -> vectorcraft_render::effects::WrittenLayers {
        vectorcraft_render::effects::WrittenLayers {
            hidden: self.hidden != HiddenArtwork::Omitted,
            non_printing: self.non_printing,
            hidden_objects: self.hidden == HiddenArtwork::Included,
            masks: self.masks,
            tiles: self.tiles,
        }
    }
}

/// `doc` with each placed document as a group of the art that a picture or a file shows for it
/// ([`Document::placed_as_groups_awaiting_faces`]), for the checks that look at objects one by one. That is the art
/// of the file, or the preview stored for one that cannot be read. Strokes name the brushes of their own file
/// ([`vectorcraft_brush::with_placed_brushes`]). Hidden objects in the layers that `hidden` leaves out are taken out first,
/// so that the files placed in them are not read. Where `hidden` lets a file hold hidden objects, this leaves out those
/// of the placed files, which no file holds. A picture draws the files placed in others past the limit at which a vector
/// file has their previews, so for one the art of those counts too ([`Document::with_bitmap_placed_art`]). When the
/// groups would hold more than [`PlacedCounts::MOST`] objects, the placed documents stay, with their files read, and
/// [`stored_art`] gives the art of each.
pub(super) fn with_placed_as_groups(doc: &Document, held: HeldArt) -> Cow<'_, Document> {
    let hidden = held.hidden;
    let scoped = if hidden != HiddenArtwork::Included && doc.has_placed() {
        let (mut shown, mut masks) = (doc.clone(), ChangedMasks::default());
        shown.layers = doc.layers.iter().filter_map(|n| shown_node_with_masks(n, hidden, &mut masks)).collect();
        Cow::Owned(vectorcraft_brush::with_placed_brushes(&shown).into_owned())
    } else {
        vectorcraft_brush::with_placed_brushes(doc)
    };
    let mounted = if held.is_picture() { scoped.with_bitmap_placed_art().0 } else { scoped.with_placed_art() };
    let read = match mounted {
        Cow::Borrowed(_) => None,
        Cow::Owned(read) => Some(read),
    };
    let Some(mut out) = read else { return scoped };
    if hidden != HiddenArtwork::Omitted {
        for (key, art) in out.placed_art() {
            let shown = shown_node(&art, HiddenArtwork::Omitted).unwrap_or_else(|| Arc::new(Node::group(art.id, vec![])));
            if !Arc::ptr_eq(&shown, &art) {
                out.set_placed_art(&key, shown);
            }
        }
    }
    let mut counts = PlacedCounts { doc: &out, art: vec![], files: HashMap::new(), masks: HashMap::new() };
    let fits = out.art_roots().try_fold(PlacedCounts::MOST, |left, root| left.checked_sub(counts.added(root))).is_some();
    if fits {
        out.placed_as_groups_awaiting_faces();
        vectorcraft_render::effects::settle_document_pieces(&mut out);
    }
    Cow::Owned(out)
}

/// `doc`, its placed documents groups already, without the brushes of strokes at weight 0. Strokes in a blend keep
/// theirs, because its steps can have a weight between those of its members, and so do the strokes in symbols when a
/// blend holds an instance of any. A stroke without paint keeps its brush too: an instance that paints it gives it a
/// weight. For the same reason all strokes in symbols keep theirs when an instance takes the paint off a stroke, which a
/// later change of that instance can paint.
fn without_weightless_brushes(doc: Cow<'_, Document>) -> Cow<'_, Document> {
    fn weightless(stroke: &vectorcraft_doc::StrokeLayer) -> bool {
        stroke.brush.is_some() && stroke.width <= 0.0 && !stroke.paint.is_none()
    }
    fn has_one(n: &Node) -> bool {
        let type_path = if let NodeKind::Text(t) = &n.kind { t.type_path_appearance() } else { None };
        let mut items = n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items));
        items.any(|item| matches!(item, AppearanceItem::Stroke(s) if weightless(s)))
    }
    fn drop_brushes(look: &mut vectorcraft_doc::Appearance) {
        for item in &mut look.items {
            if let AppearanceItem::Stroke(stroke) = item
                && weightless(stroke)
            {
                stroke.brush = None;
            }
        }
    }
    fn take_off(n: &mut Arc<Node>, masks: &mut ChangedMasks) {
        if matches!(n.kind, NodeKind::Blend { .. }) {
            return;
        }
        if has_one(n) {
            let n = Arc::make_mut(n);
            drop_brushes(&mut n.appearance);
            if let NodeKind::Text(t) = &mut n.kind
                && let Some(look) = &mut t.type_path_paint
            {
                drop_brushes(look);
            }
        }
        if let Some(mask) = n.extras().mask.as_ref() {
            let changed = masks.changed(&mask.art, |art, masks| {
                let mut edited = art.clone();
                take_off(&mut edited, masks);
                (!Arc::ptr_eq(&edited, art)).then_some(edited)
            });
            if let Some(art) = changed
                && let Some(mask) = Arc::make_mut(n).extras_mut().mask.as_mut()
            {
                mask.art = art;
            }
        }
        edit_children(n, &mut |child| take_off(child, masks));
    }

    if !doc.any_node(has_one) {
        return doc;
    }
    let places_symbol = |n: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |c| {
            found = found || matches!(c.kind, NodeKind::SymbolInstance { .. });
        });
        found
    };
    let clears_stroke = |n: &Node| n.extras().symbol_overrides.iter().any(|o| o.stroke.as_ref().is_some_and(|paint| paint.is_none()));
    let in_symbols = !doc.any_node(|n| clears_stroke(n) || matches!(n.kind, NodeKind::Blend { .. }) && places_symbol(n));
    let mut out = doc.into_owned();
    let mut masks = ChangedMasks::default();
    let symbols = out.symbols.iter_mut().filter(|_| in_symbols).map(|s| &mut s.art);
    for art in out.layers.iter_mut().chain(symbols).chain(out.patterns.iter_mut().flat_map(|p| &mut p.art)) {
        take_off(art, &mut masks);
    }
    Cow::Owned(out)
}

/// Changes each child of `n` with `edit`. `n` is copied only when a child changes.
fn edit_children(n: &mut Arc<Node>, edit: &mut dyn FnMut(&mut Arc<Node>)) {
    for i in 0..n.children().map_or(0, |children| children.len()) {
        let Some(mut child) = n.children().and_then(|children| children.get(i)).cloned() else { continue };
        let before = Arc::as_ptr(&child);
        edit(&mut child);
        if Arc::as_ptr(&child) != before
            && let Some(slot) = Arc::make_mut(n).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = child;
        }
    }
}

/// `doc` with an empty group for the art of each of its own brushes, except a brush whose art shows a placed document. The
/// brushes of placed files stay as they are.
fn without_own_brush_art(doc: &Document) -> Cow<'_, Document> {
    if !doc.unknown.contains_key(vectorcraft_brush::DOC_KEY) {
        return Cow::Borrowed(doc);
    }
    let mut copy = doc.clone();
    let mut brushes = vectorcraft_brush::library(doc);
    for brush in &mut brushes {
        let (empty, art) = brush.apart();
        copy.layers = art;
        copy.drop_lookup_cache();
        if drawn_resources(&copy, false, None).files.is_empty() {
            *brush = empty;
        }
    }
    let mut out = doc.clone();
    vectorcraft_brush::store(&mut out, &brushes);
    Cow::Owned(out)
}

/// How many objects groups of their art in place of the placed documents of `doc` would add.
struct PlacedCounts<'a> {
    doc: &'a Document,
    /// The art counted, which keeps the addresses in `masks` in use.
    art: Vec<Arc<Node>>,
    /// The objects in the art of each file, by key, with those of the files placed in it. A file that is being counted
    /// has the largest count, so that one placed in itself does not fit.
    files: HashMap<String, usize>,
    /// What the art of each opacity mask adds. Objects can share a mask.
    masks: HashMap<*const Node, usize>,
}

impl PlacedCounts<'_> {
    /// The most objects that the groups of one document may add.
    const MOST: usize = 200_000;

    fn added(&mut self, n: &Node) -> usize {
        let mut count = if let NodeKind::PlacedDocument(p) = &n.kind { self.in_file(&p.key) } else { 0 };
        if let Some(mask) = n.extras().mask.as_deref() {
            let key = Arc::as_ptr(&mask.art);
            let in_mask = self.masks.get(&key).copied().unwrap_or_else(|| self.added(&mask.art));
            self.masks.insert(key, in_mask);
            count = count.saturating_add(in_mask);
        }
        for child in n.children().into_iter().flatten() {
            count = count.saturating_add(self.added(child));
        }
        count
    }

    fn in_file(&mut self, key: &str) -> usize {
        if let Some(count) = self.files.get(key) {
            return *count;
        }
        self.files.insert(key.to_owned(), usize::MAX);
        let mut count = 1;
        if let Some(art) = self.doc.placed_art_of(key) {
            count = art.count_with_masks().saturating_add(self.added(&art));
            self.art.push(art);
        }
        self.files.insert(key.to_owned(), count);
        count
    }
}

/// The art that the layers of `doc` draw with from elsewhere in a file that holds `held`, once each: the art of the
/// brushes of their strokes ([`DrawnResources::brushes`]) and that of the placed files that [`with_placed_as_groups`]
/// leaves placed. With `at_drawn_size`, the art of a brush with a 3D effect in Rendered mode has the size of the largest
/// copy that the strokes draw of it ([`BrushSizes`]).
fn stored_art(doc: &Document, held: HeldArt, at_drawn_size: bool) -> Vec<Arc<Node>> {
    if !doc.unknown.contains_key(vectorcraft_brush::DOC_KEY) && doc.placed_resource_documents().next().is_none() {
        return vec![];
    }
    let in_file = art_in_file(doc, held);
    let sizes = at_drawn_size.then(|| BrushSizes::of(&in_file));
    let DrawnResources { brushes: mut art, files, .. } = drawn_resources(&in_file, held.brushes, sizes);
    let files: BTreeSet<String> = files.into_iter().collect();
    art.extend(files.iter().filter_map(|key| doc.placed_art_of(key)).filter_map(|n| shown_node(&n, HiddenArtwork::Omitted)));
    art
}

/// The objects of `nodes` whose ids are not in `ids`, in their plain groups and layers. A group or layer
/// with an appearance of its own, or another object, that is in `ids` is left out whole.
fn objects_besides(nodes: &[Arc<Node>], ids: &HashSet<NodeId>) -> Vec<Arc<Node>> {
    let besides = |n: &Arc<Node>| {
        if !ids.contains(&n.id) {
            return Some(n.clone());
        }
        if !is_plain_container(n) {
            return None;
        }
        let mut rest = Node::clone(n);
        rest.extras_mut().mask = None;
        let children = rest.children_mut()?;
        *children = objects_besides(children, ids);
        Some(Arc::new(rest))
    };
    nodes.iter().filter_map(besides).collect()
}

/// `nodes` through the last object whose id is in `ids`, in the order that a bake takes them, without what
/// follows it in the plain groups and layers that hold it.
fn through_last(nodes: &[Arc<Node>], ids: &HashSet<NodeId>) -> Vec<Arc<Node>> {
    let Some(last) = nodes.iter().rposition(|n| ids.contains(&n.id)) else { return vec![] };
    let mut kept: Vec<_> = nodes.iter().take(last + 1).cloned().collect();
    if let Some(n) = kept.last_mut().filter(|n| is_plain_container(n))
        && let Some(children) = n.children()
    {
        let children = through_last(children, ids);
        if let Some(all) = Arc::make_mut(n).children_mut() {
            *all = children;
        }
    }
    kept
}

/// Whether adding the shown art leaves a layer effect incomplete after earlier art shares the limits.
fn loses_effect_after_other_art(doc: &Document, shown: &Document, held: HeldArt) -> bool {
    use vectorcraft_render::effects::layers_left_incomplete;

    let written = held.written_layers();
    let incomplete_in = |layers| vectorcraft_render::without_rasterize_band_fallbacks(|| layers_left_incomplete(doc, layers, written));
    let ids = ids_with_masks(shown);
    let baked = through_last(&doc.layers, &ids);
    let besides = objects_besides(&baked, &ids);
    incomplete_in(baked) && !incomplete_in(besides)
}

/// Whether `n` is a group or layer without an appearance of its own.
fn is_plain_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && has_plain_look(n)
}

/// Whether the appearance of `n` draws nothing and changes nothing: it has no effect that is turned on, and no fill or
/// stroke that draws.
fn has_plain_look(n: &Node) -> bool {
    !n.appearance.effects.iter().any(|e| e.visible) && !n.appearance.items.iter().any(vectorcraft_render::effects::draws)
}

/// Why 3D effects in Rendered mode draw their shaded faces and not their image in the art of `doc` over
/// `areas` that `held` lets the file hold ([`vectorcraft_render::effects::rendered::rendered_warnings`]), each
/// reason once. `None` checks the whole document, and an empty list no art ([`Encoded::areas`]). The art of a
/// symbol counts as each instance draws it ([`with_art_of_instances`]), and all of it for an instance that is
/// only partly over an area. The art of a brush counts at the largest size at which the strokes draw it ([`stored_art`]).
/// An object in a group or layer with effects counts where they draw it, and wherever it is when one of them reads
/// the members together ([`members_map`](vectorcraft_render::effects::preview::members_map)). Template layers,
/// also those in symbols and pattern tiles, give no reason, and neither do 3D effects that the file does not show
/// ([`without_unseen_faces`]), symbols, patterns and brushes that the art does not draw with
/// ([`resources_in_file`]) and the fills that Don't Fill Open Paths leaves out. The art of a placed file counts as that of
/// a group does ([`with_placed_as_groups`]), and a placed document that shows its saved preview gives no reason.
pub(super) fn shaded_faces_warnings(doc: &Document, areas: Option<&[craft_geom::Rect]>, held: HeldArt) -> Vec<String> {
    let regions = areas.unwrap_or_default();
    if areas.is_some() && regions.is_empty() {
        return vec![];
    }
    let placed = with_placed_as_groups(doc, held);
    let doc = &*if held.is_picture() { without_weightless_brushes(placed) } else { placed };
    // Finding the art over the regions measures every object, so a document without such an effect skips it.
    if !holds_rendered_effects(doc) {
        return vec![];
    }
    let crop = ArtboardCrop::Shown { masked: held.masks, elsewhere: MembersElsewhere::FacesOut };
    let mut shown = shown_art_cropped(&with_rendered_instances(doc).without_template_layers(), regions, held.hidden, crop);
    let in_images = if held.non_printing { None } else { empty_non_printing_layers(&mut shown, held) };
    let mut warnings = shaded_faces_warnings_in(&shown, held);
    if let Some(art) = in_images {
        add_each(&mut warnings, shaded_faces_warnings_in(&art, HeldArt { non_printing: true, ..held }));
    }
    warnings
}

/// `doc` as it is drawn, with the art that each instance draws of a symbol with 3D effects in Rendered mode, also those
/// in the art of the brushes that its strokes draw with ([`with_art_of_instances`]). The changes of an instance name the
/// objects in the art of its symbol by their places, so this comes before objects are left out of that art.
fn with_rendered_instances(doc: &Document) -> Document {
    let doc = doc.with_open_fills_hidden();
    let brushes = RenderedBrushes::of(&doc);
    with_art_of_instances(&doc, |n| can_render(n) || brushes.drawn_by(n))
}

/// Hide and empty the layers of `doc` that do not print, also those in the symbols, pattern tiles and opacity masks
/// that a file with `held` draws. The image of a raster effect shows all the layers in the symbols, tiles and brushes
/// that its object draws with. When such layers hold art, this gives a document of the objects in images that can draw
/// with them, which has the whole symbols and tiles.
fn empty_non_printing_layers(doc: &mut Document, held: HeldArt) -> Option<Document> {
    if let Some(layers) = super::pdf::without_left_out(&doc.layers, false) {
        doc.layers = layers;
    }
    let unprinted_in = |art: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found = found || holds_unprinted_art(n));
        found
    };
    let in_brush = |brush: &vectorcraft_brush::Brush| brush.art().into_iter().any(unprinted_in);
    let in_brushes = vectorcraft_brush::library(doc).iter().any(in_brush)
        || vectorcraft_brush::mounted_libraries(doc).any(|(_, brushes)| brushes.values().any(in_brush));
    if !in_brushes && !doc.any_node(holds_unprinted_art) {
        return None;
    }
    let mut source = doc.clone();
    // Each tree of art as it prints, with the objects in it that the file draws into images.
    let tree = || PrintedTree { doc: &source, held, roots: HashMap::new(), images: vec![] };
    let printed = |art: &[Arc<Node>]| {
        let mut tree = tree();
        let art: Vec<Arc<Node>> = art.iter().map(|n| tree.printed(n, true)).collect();
        (art, tree.images)
    };
    let (layers, mut images) = printed(&source.layers);
    doc.layers = layers;
    let mut in_definitions = vec![];
    for symbol in &mut doc.symbols {
        let mut tree = tree();
        symbol.art = tree.printed_root(&symbol.art, true);
        in_definitions.push(((false, symbol.name.clone()), tree.images));
    }
    for pattern in &mut doc.patterns {
        let (art, images) = printed(&pattern.art);
        pattern.art = art;
        in_definitions.push(((true, pattern.name.clone()), images));
    }
    let drawn = resources_in_file(doc, held).names;
    images.extend(in_definitions.into_iter().filter(|(name, _)| drawn.contains(name)).flat_map(|(_, images)| images));
    let users = ArtUsers::of(&source, unprinted_in);
    images.retain(|n| in_brushes || users.includes(n));
    if images.is_empty() {
        return None;
    }
    source.layers.clear();
    // Objects of different trees can have the same id.
    Some(with_art_as_symbols(source, images))
}

/// The part of `n`, an object with raster effects, that their image shows. The file draws its opacity mask as art
/// around the image. When a path with several fills and strokes has raster effects only on some of them, the others
/// stay outside the image, and so do the effects of the path.
fn art_in_image(n: &Node) -> Node {
    use vectorcraft_render::effects::{addons::halftone::has_halftone, draws, raster_effects};

    let mut art = n.clone().with_mask(None);
    if crate::cmd::rasterfx::splits_items(n) && raster_effects(&n.appearance.effects).is_empty() && !has_halftone(n) {
        art.appearance.effects.clear();
        art.appearance.items.retain(|i| draws(i) && !raster_effects(i.effects()).is_empty());
    }
    art
}

/// Whether `n` is a layer with art that does not print.
fn holds_unprinted_art(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Layer { children, template, printable, .. } if !children.is_empty() && (*template || !*printable))
}

/// One tree of the art of `doc` while the layers in it that do not print are emptied.
struct PrintedTree<'a> {
    doc: &'a Document,
    held: HeldArt,
    /// The art of each mask, and whether it is drawn, with that art as it prints. Objects can share a mask.
    roots: HashMap<(*const Node, bool), Arc<Node>>,
    /// What the file draws into images ([`art_in_image`]).
    images: Vec<Arc<Node>>,
}

impl PrintedTree<'_> {
    /// `n` with the layers that do not print hidden and emptied, also those in opacity masks. An object that the file
    /// draws into an image keeps its members and their masks. `drawn` is whether the file draws what holds `n`.
    fn printed(&mut self, n: &Arc<Node>, drawn: bool) -> Arc<Node> {
        use crate::cmd::fonts::EffectImages;

        if holds_unprinted_art(n) {
            let emptied = super::pdf::without_left_out(std::slice::from_ref(n), false);
            return emptied.and_then(|mut art| art.pop()).unwrap_or_else(|| n.clone());
        }
        let drawn = drawn && n.opacity > 0.0 && (n.visible || self.held.hidden != HiddenArtwork::Omitted);
        let in_image = EffectImages::RasterEffects.sample(self.doc, n);
        if in_image && drawn {
            self.images.push(Arc::new(art_in_image(n)));
        }
        let mut printed = n.clone();
        if let Some(children) = n.children().filter(|_| !in_image) {
            let kept: Vec<Arc<Node>> = children.iter().map(|c| self.printed(c, drawn)).collect();
            if kept.iter().zip(children).any(|(a, b)| !Arc::ptr_eq(a, b))
                && let Some(all) = Arc::make_mut(&mut printed).children_mut()
            {
                *all = kept;
            }
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|_| self.held.masks) {
            let art = self.printed_root(&mask.art, drawn && !mask.disabled);
            if !Arc::ptr_eq(&art, &mask.art)
                && let Some(mask) = Arc::make_mut(&mut printed).extras_mut().mask.as_mut()
            {
                mask.art = art;
            }
        }
        printed
    }

    /// [`Self::printed`] of the art of a symbol or an opacity mask, which is drawn whether or not its root is visible.
    fn printed_root(&mut self, art: &Arc<Node>, drawn: bool) -> Arc<Node> {
        let key = (Arc::as_ptr(art), drawn);
        if let Some(printed) = self.roots.get(&key) {
            return printed.clone();
        }
        let shown = vectorcraft_doc::symbol_overrides::root_shown(art);
        let printed = self.printed(&shown, drawn);
        let printed = if Arc::ptr_eq(&printed, &shown) { art.clone() } else { printed };
        self.roots.insert(key, printed.clone());
        printed
    }
}

/// What the layers of `doc` draw ([`drawn_resources`]) in a file that holds `held` ([`art_in_file`]).
fn resources_in_file(doc: &Document, held: HeldArt) -> DrawnResources {
    drawn_resources(&art_in_file(doc, held), held.brushes, None)
}

/// `doc` with the art that a file with `held` draws with. What objects at 0% opacity use does not count, and neither do
/// patterns under the base color of a 3D effect ([`without_covered_patterns`]).
fn art_in_file(doc: &Document, held: HeldArt) -> Document {
    let mut art = doc.clone();
    without_covered_patterns(&mut art);
    if !held.masks {
        art.edit_nodes_where(|n| n.extras().mask.is_some(), |n| n.extras_mut().mask = None);
    }
    if !held.tiles {
        art.patterns.iter_mut().for_each(|p| p.art.clear());
    }
    // `drawn_definitions` counts what the art of a symbol or a mask uses also when that art is at 0% opacity, where it
    // draws nothing.
    art.symbols.iter_mut().filter(|s| s.art.opacity <= 0.0).for_each(|s| s.art = Arc::new(Node::group(NodeId(0), vec![])));
    art.edit_nodes_where(|n| n.extras().mask.as_ref().is_some_and(|m| m.art.opacity <= 0.0), |n| n.extras_mut().mask = None);
    art
}

/// `doc` with only the symbols and patterns that its layers draw in a file that holds `held` ([`resources_in_file`]).
fn with_drawn_definitions(mut doc: Document, held: HeldArt) -> Document {
    if doc.symbols.is_empty() && doc.patterns.is_empty() {
        return doc;
    }
    let mut used = resources_in_file(&doc, held).names;
    // The first of a name is the one drawn.
    doc.symbols.retain(|s| used.remove(&(false, s.name.clone())));
    doc.patterns.retain(|p| used.remove(&(true, p.name.clone())));
    doc
}

/// Can an object of `doc` have a 3D effect in Rendered mode ([`can_render`]), or one in the art of its stored brushes, of
/// the placed files that it has read or of their brushes?
pub(super) fn holds_rendered_effects(doc: &Document) -> bool {
    let in_brush = |brush: &vectorcraft_brush::Brush| brush.art().into_iter().any(holds_rendered);
    doc.any_node(can_render)
        || doc.unknown.contains_key(vectorcraft_brush::DOC_KEY) && vectorcraft_brush::library(doc).iter().any(in_brush)
        || doc.placed_art().iter().any(|(_, art)| holds_rendered(art))
        || vectorcraft_brush::mounted_libraries(doc).any(|(_, brushes)| brushes.values().any(in_brush))
}

/// [`with_art_as_symbols`] for the art of brushes and placed files ([`stored_art`]). Objects in such art can share an id, so
/// each one gets an id of its own. New ids give each object its own copy of an opacity mask that it shares, so art that
/// holds more than [`PlacedCounts::MOST`] objects with these copies keeps its ids.
fn with_stored_as_symbols(mut doc: Document, stored: Vec<Arc<Node>>) -> Document {
    let mut all = Vec::with_capacity(stored.len());
    for art in stored {
        let fits = art.count_with_masks() <= PlacedCounts::MOST;
        all.push(if fits { Arc::new(doc.reid_drawn(Node::clone(&art))) } else { art });
    }
    with_art_as_symbols(doc, all)
}

/// `doc` with each tree of `art` as a symbol, and with an instance of each symbol in one group in front.
fn with_art_as_symbols(mut doc: Document, art: Vec<Arc<Node>>) -> Document {
    let existing: HashSet<String> = doc.symbols.iter().map(|s| s.name.clone()).collect();
    let mut instances = vec![];
    for (i, art) in art.into_iter().enumerate() {
        let mut name = format!("\0art {i}");
        while existing.contains(&name) {
            name.insert(0, '\0');
        }
        let instance = NodeKind::SymbolInstance { symbol: name.clone(), xf: craft_geom::Affine::IDENTITY };
        instances.push(Arc::new(Node::new(doc.alloc_id(), instance)));
        doc.symbols.push(Symbol { name, art, dynamic: false });
    }
    let id = doc.alloc_id();
    doc.layers.push(Arc::new(Node::group(id, instances)));
    doc
}

/// [`shaded_faces_warnings`] of all the art of `shown`, template layers included. Only the art of brushes is without the
/// layers that `held` leaves out.
fn shaded_faces_warnings_in(shown: &Document, held: HeldArt) -> Vec<String> {
    use vectorcraft_render::effects::three_d_document;

    let faces_in = |art: &Document| without_unseen_faces(&with_rendered_instances(art), held);
    let mut drawn = faces_in(shown);
    // This art counts as that of a symbol with an instance outside every group does.
    let mut stored = stored_art(&drawn, held, true);
    if !held.non_printing {
        let mut tree = PrintedTree { doc: &drawn, held, roots: HashMap::new(), images: vec![] };
        stored = stored.iter().map(|art| tree.printed_root(art, false)).collect();
    }
    if !stored.is_empty() {
        drawn = faces_in(&with_stored_as_symbols(shown.clone(), stored));
    }
    let shown = with_drawn_definitions(drawn, held);
    // Each tree of art with whether it is the layers.
    let mut trees: Vec<(Vec<Arc<Node>>, bool)> = shown.symbols.iter().map(|s| (vec![s.art.clone()], false)).collect();
    trees.extend(shown.patterns.iter().filter(|_| held.tiles).map(|p| (p.art.clone(), false)));
    trees.push((shown.layers.clone(), true));
    let (mut warnings, mut masks) = (vec![], HashSet::new());
    let mut tree = shown.clone();
    while let Some((art, layers)) = trees.pop() {
        let (mut found, mut placed) = (vec![], vec![]);
        let mut left: Vec<&Node> = art.iter().map(|n| &**n).collect();
        while let Some(n) = left.pop() {
            if n.opacity <= 0.0 {
                continue;
            }
            if !n.visible {
                // The effects of the groups and layers around a hidden object leave it as it is.
                let mut apart = n.clone();
                apart.visible = true;
                trees.push((vec![Arc::new(apart)], false));
                continue;
            }
            if renders(n) {
                found.push(n);
            }
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) || held.masks && n.extras().mask.is_some() {
                placed.push(n);
            }
            left.extend(n.children().into_iter().flatten().map(|c| &**c));
            // Objects can share a mask.
            if held.masks
                && let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled)
                && masks.insert(Arc::as_ptr(&mask.art))
            {
                trees.push((vec![mask.art.clone()], false));
            }
        }
        if !layers && found.is_empty() && !placed.into_iter().any(|n| places_rendered_members(&shown, n, held.masks)) {
            continue;
        }
        // Ids are local to the tree. Start its lookups with an index of its own.
        tree.layers = art.clone();
        tree.drop_lookup_cache();
        let within = three_d_document(&tree, found.iter().copied());
        let roots = art.iter().filter(|n| n.opacity > 0.0);
        let members = roots.filter_map(|root| members_rendered_warning_in(&within, root, held.masks));
        add_each(&mut warnings, found.iter().flat_map(|n| rendered_warnings(&within, n)).chain(members));
    }
    warnings
}

/// Add to `warnings` those of `more` that are not in it already.
fn add_each(warnings: &mut Vec<String>, more: impl IntoIterator<Item = String>) {
    for warning in more {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
}

/// Add to `warnings` those of [`shaded_faces_warnings`] that are not in it already.
pub(crate) fn note_shaded_faces(doc: &Document, areas: Option<&[craft_geom::Rect]>, held: HeldArt, warnings: &mut Vec<String>) {
    add_each(warnings, shaded_faces_warnings(doc, areas, held));
}

/// [`note_shaded_faces`] for a file that holds `held` of all the art of `doc`, also of its template layers, as an
/// editing copy for other apps does ([`HeldArt::editing_copy`]).
pub(super) fn note_all_shaded_faces(doc: &Document, held: HeldArt, warnings: &mut Vec<String>) {
    let doc = &*with_placed_as_groups(doc, held);
    if holds_rendered_effects(doc) {
        add_each(warnings, shaded_faces_warnings_in(&shown_art(&with_rendered_instances(doc), &[], held.hidden), held));
    }
}

/// Whether an effect that baking all of `doc` left incomplete
/// ([`vectorcraft_render::effects::incomplete_bakes`]) can be in the art over `regions` that `held` lets the
/// file hold, including sources whose raster padding reaches a region. It is when baking that art alone
/// leaves one incomplete, or when baking it with the other art before it does and that other art alone leaves
/// none, because the two share a limit. Pattern tiles share limits with all layers. Placed files are
/// baked before the layers, and clipping copies are checked across the whole document.
/// Template layers are excluded. An empty region list checks the whole document. A bake counts the symbols and
/// patterns of every brush in the library. Where `held` leaves out the brushes of strokes at weight 0 or of all strokes,
/// no brush counts here, and [`note_incomplete_effects`] checks the brushes that the strokes draw with.
pub(crate) fn shows_incomplete_effect(doc: &Document, regions: &[craft_geom::Rect], held: HeldArt) -> bool {
    let mut scoped = vectorcraft_brush::with_placed_brushes(doc);
    let mut shown = held_art_over(&raster_art_over_any(&scoped, regions), &[], held, MembersElsewhere::Whole);
    if !(held.brushes && held.weightless_brushes) && shown.unknown.remove(vectorcraft_brush::DOC_KEY).is_some() {
        scoped.to_mut().unknown.remove(vectorcraft_brush::DOC_KEY);
    }
    loses_effect_in(&scoped, &shown, held)
}

/// `doc` with the art shown in `regions` ([`shown_art_in`]) that `held` lets a file hold. Template layers are left
/// out. `elsewhere` is for the members that a group draws outside the regions. An empty region list includes the whole
/// document.
fn held_art_over(doc: &Document, regions: &[craft_geom::Rect], held: HeldArt, elsewhere: MembersElsewhere) -> Document {
    let mut shown = shown_art_cropped(doc, regions, held.hidden, ArtboardCrop::Shown { masked: held.masks, elsewhere });
    if let Some(layers) = super::pdf::without_left_out(&shown.layers, held.non_printing) {
        shown.layers = layers;
    }
    shown
}

/// Add [`INCOMPLETE_EFFECTS`](vectorcraft_render::effects::INCOMPLETE_EFFECTS) to `warnings`, once, when an
/// effect in the art over one of `areas` that `held` lets a file of `doc` hold could not be applied in full. This is
/// for pictures, and for vector files of a document that places others ([`super::encode::places_files`]).
/// Each area is that of a picture or a page of its own. The renderer applies effects as it draws and does not count
/// those it leaves incomplete, and a vector writer does the same with the effects of placed files. So this bakes the
/// art over each area to find them, with the symbols, pattern tiles and placed files it uses. Each live object may
/// make as much as when it is drawn, and an effect that does not fit in the limit on the whole check counts as
/// incomplete ([`leaves_drawn_effect_incomplete`]).
/// The art of one picture takes nothing from what the effects in another may make. Members of a clip
/// group outside its clipping path do not count. Neither do the effects of a member that its group draws outside the
/// area, unless an effect of the group reads the members together ([`MembersElsewhere::EffectsOff`]). Objects at 0%
/// opacity do not count where `held` leaves them out ([`leave_out_clear_art`]). The art of a brush counts for the
/// strokes that draw with it, which strokes at weight 0 do not in a picture ([`without_weightless_brushes`]), and strokes
/// too short for the first copy of a scatter brush do not in any file ([`BrushTiles::drawn_by`]). In a vector file the
/// writer counts the brush art that strokes draw, so this check skips the document's own brushes except those whose art
/// shows a placed document ([`without_own_brush_art`]). The art of a placed file counts as that of a group
/// ([`with_placed_as_groups`]). The fill of an open path that the document setup leaves out does not count
/// ([`Document::with_open_fills_hidden`]). `None` checks the whole document, and an empty list no art
/// ([`Encoded::areas`]).
///
/// [`leaves_drawn_effect_incomplete`]: vectorcraft_render::effects::leaves_drawn_effect_incomplete
pub(crate) fn note_incomplete_effects(doc: &Document, areas: Option<&[craft_geom::Rect]>, held: HeldArt, warnings: &mut Vec<String>) {
    use vectorcraft_render::effects::{INCOMPLETE_EFFECTS, leaves_drawn_effect_incomplete};

    if areas.is_some_and(<[_]>::is_empty) || warnings.iter().any(|w| w == INCOMPLETE_EFFECTS) {
        return;
    }
    let shows = || {
        let doc = &*doc.without_template_sublayers();
        let doc = &*doc.with_open_fills_hidden();
        let doc = &*if held.weightless_brushes { without_own_brush_art(doc) } else { Cow::Borrowed(doc) };
        let placed = with_placed_as_groups(doc, held);
        let mut scoped = if held.is_picture() { without_weightless_brushes(placed) } else { placed };
        if !held.clear {
            scoped = with_clear_art_of_instances(scoped);
        }
        if !scoped.symbols.is_empty() {
            add_effects_off_symbols(scoped.to_mut());
        }
        let shows_in = |regions: &[craft_geom::Rect]| {
            let mut shown = held_art_over(&scoped, regions, held, MembersElsewhere::EffectsOff);
            let whole = shown.clone();
            if !held.clear {
                leave_out_clear_art(&mut shown);
            }
            // An instance in the art of a brush can show an object that is clear in the symbol, so this looks for clear
            // art with that instance in the document.
            let mut stored = with_stored_art(whole, &shown, held);
            if !held.clear {
                stored.iter_mut().for_each(leave_out_clear_art);
            }
            // A bake counts the patterns and symbols of every brush in the library, also of those that no stroke uses.
            let incomplete = |mut doc: Document| {
                doc.unknown.remove(vectorcraft_brush::DOC_KEY);
                without_covered_patterns(&mut doc);
                probing_bake(|| leaves_drawn_effect_incomplete(&doc, held.written_layers()))
            };
            incomplete(shown) || stored.is_some_and(incomplete)
        };
        areas.map_or_else(|| shows_in(&[]), |areas| areas.chunks(1).any(shows_in))
    };
    if vectorcraft_brush::without_counting_cuts(shows) {
        warnings.push(INCOMPLETE_EFFECTS.to_owned());
    }
}

/// Leaves out of the layers of `doc` the objects at 0% opacity that a picture shows nothing of. In a group or layer whose
/// effects draw each member as they would without the others ([`members_map`]), such an object stays
/// [`with_effects_off`], because the effects measure it with the other members. The objects stay as they are in a
/// knockout group or page, unless their knockout shape follows their opacity, in clipping paths, in live objects and
/// Image Trace objects, and in groups and layers with a fill, a stroke or any other effect.
///
/// Such an object in the art of a symbol, a pattern tile or an opacity mask stays with its effects off too, because the
/// changes of an instance name the objects of that art by their places. It stays as it is in all of them when `doc` has
/// a knockout group or page, and in the symbols that [`symbols_read_whole`] gives.
///
/// [`members_map`]: vectorcraft_render::effects::preview::members_map
fn leave_out_clear_art(doc: &mut Document) {
    /// What stays the same through the whole document.
    struct ClearArt<'a> {
        doc: &'a Document,
        off: EffectsOffSymbols,
        /// Whether the objects of opacity masks are looked at.
        in_masks: bool,
    }

    /// Takes these objects out of `art`, or turns their effects off when an effect around `art` has `measured` it.
    /// `knockout` tells whether an object of `art` is in a knockout group or page. Nothing is copied where there are
    /// none.
    fn leave_out(
        all: &ClearArt<'_>,
        art: &mut Vec<Arc<Node>>,
        clip: Option<usize>,
        knockout: &dyn Fn(NodeId) -> bool,
        measured: bool,
        masks: &mut ChangedMasks,
    ) {
        let clear = |at: usize, n: &Node| clip != Some(at) && n.opacity <= 0.0 && (n.knockout_shape || !knockout(n.id));
        let path = clip.and_then(|at| art.get(at)).map(Arc::as_ptr);
        if measured {
            for (at, n) in art.iter_mut().enumerate() {
                if clear(at, n) && effects_to_turn_off(n, &all.off) {
                    *n = Arc::new(with_effects_off(n, &all.off));
                }
            }
        } else {
            let mut at = 0;
            art.retain(|n| {
                let stays = !clear(at, n);
                at += 1;
                stays
            });
        }
        for n in art {
            // The members of a group that clips give it their shapes, whatever their opacity.
            if path == Some(Arc::as_ptr(n)) {
                continue;
            }
            if all.in_masks {
                leave_out_of_mask(all, n, masks);
            }
            let wanted = |c: &Node| c.opacity <= 0.0 || all.in_masks && c.extras().mask.is_some();
            let found = n
                .children()
                .into_iter()
                .flatten()
                .any(|c| c.try_walk(&mut |c| if wanted(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break());
            if !found || reads_members(all.doc, n) {
                continue;
            }
            let (clip, knockout, measured) = (n.clipping_path_index(), n.knocks_out(knockout(n.id)), measured || !has_plain_look(n));
            if let Some(members) = Arc::make_mut(n).children_mut() {
                leave_out(all, members, clip, &|_| knockout, measured, masks);
            }
        }
    }
    /// Turns off the effects of these objects in the opacity mask of `n`.
    fn leave_out_of_mask(all: &ClearArt<'_>, n: &mut Arc<Node>, masks: &mut ChangedMasks) {
        let Some(art) = n.extras().mask.as_ref().map(|mask| mask.art.clone()) else { return };
        let changed = masks.changed(&art, |art, masks| {
            let mut edited = vec![art.clone()];
            leave_out(all, &mut edited, None, &|_| false, true, masks);
            edited.pop().filter(|edited| !Arc::ptr_eq(edited, art))
        });
        if let Some(art) = changed
            && let Some(mask) = Arc::make_mut(n).extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
    }

    let whole = doc.clone();
    let holds_clear = |art: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found = found || n.opacity <= 0.0);
        found
    };
    let in_knockout_page = whole.layers_in_knockout_page();
    let knocks_out = whole.layers.iter().any(|layer| in_knockout_page(layer.id)) || whole.any_node(|n| n.knocks_out(false));
    let in_masks = !knocks_out && {
        let looked = RefCell::new(HashSet::new());
        whole.any_node(|n| n.extras().mask.as_ref().is_some_and(|m| looked.borrow_mut().insert(Arc::as_ptr(&m.art)) && holds_clear(&m.art)))
    };
    let all = ClearArt { doc: &whole, off: EffectsOffSymbols::of(&whole), in_masks };
    let mut masks = ChangedMasks::default();
    leave_out(&all, &mut doc.layers, None, &in_knockout_page, false, &mut masks);
    if knocks_out || !whole.symbols.iter().map(|s| &s.art).chain(whole.patterns.iter().flat_map(|p| &p.art)).any(|art| holds_clear(art)) {
        return;
    }
    let read = symbols_read_whole(&whole);
    for symbol in doc.symbols.iter_mut().filter(|s| !read.contains(&s.name)) {
        let mut art = vec![symbol.art.clone()];
        leave_out(&all, &mut art, None, &|_| false, true, &mut masks);
        symbol.art = art.pop().unwrap_or_else(|| symbol.art.clone());
    }
    for pattern in &mut doc.patterns {
        leave_out(&all, &mut pattern.art, None, &|_| false, true, &mut masks);
    }
}

/// Whether `n` can draw the objects in it otherwise than each of them alone: it is no group or layer that only holds or
/// clips them, it has an Image Trace, or an effect of it reads them together
/// ([`members_map`](vectorcraft_render::effects::preview::members_map)).
fn reads_members(doc: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects::{holds_or_clips_members, preview::members_map};

    !holds_or_clips_members(n) || n.extras().trace.is_some() || !has_plain_look(n) && members_map(doc, n).is_none()
}

/// The names of the symbols whose art can show something of an object at 0% opacity: those with an instance in an object
/// that [`reads_members`] or in a clipping path, with one that has an effect or gives a part of the art another opacity,
/// those that a 3D effect maps onto a surface or that type shows as a graphic, and those that the art of such a symbol
/// shows.
fn symbols_read_whole(doc: &Document) -> HashSet<String> {
    struct Reads<'a> {
        doc: &'a Document,
        names: Vec<String>,
        /// The art of the opacity masks looked at, with whether it was in an object that reads its members.
        masks: HashSet<(*const Node, bool)>,
    }
    impl Reads<'_> {
        fn look(&mut self, n: &Node, read: bool) {
            self.names.extend(mapped_symbols(n));
            match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => {
                    let shows = |opacity: f32| opacity > 0.0 || opacity.is_nan();
                    let changed = n.extras().symbol_overrides.iter().any(|o| o.opacity.is_some_and(shows));
                    let effects =
                        n.appearance.effects.iter().any(|e| e.visible) || n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible));
                    if read || changed || effects {
                        self.names.push(symbol.clone());
                    }
                }
                NodeKind::Text(t) => self.names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref().map(|art| art.symbol.clone()))),
                _ => {}
            }
            if let Some(mask) = n.extras().mask.as_deref()
                && self.masks.insert((Arc::as_ptr(&mask.art), read))
            {
                self.look(&mask.art, read);
            }
            let Some(children) = n.children().filter(|children| !children.is_empty()) else { return };
            let (read, clip) = (read || reads_members(self.doc, n), n.clipping_path_index());
            for (at, c) in children.iter().enumerate() {
                self.look(c, read || clip == Some(at));
            }
        }
    }

    let art: HashMap<&str, &Arc<Node>> = doc.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect();
    let mut reads = Reads { doc, names: vec![], masks: HashSet::new() };
    let tiles = doc.patterns.iter().flat_map(|p| &p.art);
    doc.layers.iter().chain(art.values().copied()).chain(tiles).for_each(|n| reads.look(n, false));
    let mut whole = HashSet::new();
    while let Some(name) = reads.names.pop() {
        let found = art.get(name.as_str());
        if whole.insert(name)
            && let Some(art) = found
        {
            reads.look(art, true);
        }
    }
    whole
}

/// The names of the symbols that a document has a second time with the effects in their art turned off
/// ([`add_effects_off_symbols`]).
#[derive(Default)]
struct EffectsOffSymbols(HashSet<String>);

impl EffectsOffSymbols {
    /// What the name of such a symbol begins with, before the name of the symbol it is made of.
    const PREFIX: &'static str = "\0effects off\0";

    fn of(doc: &Document) -> Self {
        Self(doc.symbols.iter().filter_map(|s| s.name.strip_prefix(Self::PREFIX)).map(str::to_owned).collect())
    }

    fn name(symbol: &str) -> String {
        format!("{}{symbol}", Self::PREFIX)
    }
}

/// Add to `doc` a second symbol for each one that shows something that [`with_effects_off`] turns off, itself or through
/// another symbol. An object that is measured and not drawn shows the second one.
fn add_effects_off_symbols(doc: &mut Document) {
    let none = EffectsOffSymbols::default();
    let holds = |art: &Node| effects_to_turn_off(art, &none);
    if !doc.symbols.iter().any(|s| holds(&s.art)) {
        return;
    }
    let users = ArtUsers::of(doc, holds);
    let mut off = EffectsOffSymbols::default();
    let wanted: Vec<_> = doc.symbols.iter().filter(|s| holds(&s.art) || users.includes(&s.art)).cloned().collect();
    off.0.extend(wanted.iter().map(|s| s.name.clone()));
    let mut made = HashSet::new();
    for symbol in wanted {
        // The first of a name is the one drawn.
        if made.insert(symbol.name.clone()) {
            let art = Arc::new(with_effects_off(&symbol.art, &off));
            doc.symbols.push(Symbol { name: EffectsOffSymbols::name(&symbol.name), art, dynamic: symbol.dynamic });
        }
    }
}

/// Whether `n` or an object in it has something that [`with_effects_off`] turns off or takes away. An instance has when
/// its symbol is one of `off`.
fn effects_to_turn_off(n: &Node, off: &EffectsOffSymbols) -> bool {
    let has = |n: &Node| {
        has_own_effects(n)
            || n.extras().mask.is_some()
            || !n.extras().symbol_overrides.is_empty()
            || matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if off.0.contains(symbol))
    };
    n.try_walk(&mut |c| if has(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// Whether `n` itself has an effect that is turned on, a brush or a pattern, or is a Repeater that an effect of its
/// boundary distorts, or area type or type on a path with an appearance of its path.
fn has_own_effects(n: &Node) -> bool {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::swatches::node_paints;

    n.appearance.effects.iter().any(|fx| fx.visible)
        || n.appearance
            .items
            .iter()
            .any(|i| i.effects().iter().any(|fx| fx.visible) || matches!(i, AppearanceItem::Stroke(stroke) if stroke.brush.is_some()))
        || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.is_some())
        || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
        || node_paints(n).any(|paint| matches!(paint, Paint::Pattern { .. }))
}

/// `doc` with the art that each instance draws of a symbol with an effect ([`with_art_of_instances`]), when a symbol
/// holds an object at 0% opacity or an instance gives a part of its art that opacity. The same document otherwise.
fn with_clear_art_of_instances(doc: Cow<'_, Document>) -> Cow<'_, Document> {
    let mut masks = HashSet::new();
    let mut clear = false;
    for symbol in &doc.symbols {
        vectorcraft_doc::swatches::walk_with_masks_once(&symbol.art, &mut masks, &mut |n| clear = clear || n.opacity <= 0.0);
    }
    let hides = |n: &Node| n.extras().symbol_overrides.iter().any(|o| o.opacity.is_some_and(|opacity| opacity <= 0.0));
    if clear || doc.any_node(hides) { Cow::Owned(with_art_of_instances(&doc, has_own_effects)) } else { doc }
}

/// `n` with its effects and those of the objects in it turned off, and without their opacity masks, their brushes and
/// the distortion of their Repeaters. Black takes the place of their patterns, and the second symbol that of one of
/// `off`.
fn with_effects_off(n: &Node, off: &EffectsOffSymbols) -> Node {
    fn turn_off(look: &mut vectorcraft_doc::Appearance) {
        look.effects.iter_mut().for_each(|fx| fx.visible = false);
        for item in &mut look.items {
            item.effects_mut().iter_mut().for_each(|fx| fx.visible = false);
            if let AppearanceItem::Stroke(stroke) = item {
                stroke.brush = None;
            }
        }
    }

    let mut n = n.clone().with_mask(None);
    turn_off(&mut n.appearance);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(look) = &mut t.type_path_paint
    {
        turn_off(look);
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind
        && off.0.contains(symbol)
    {
        *symbol = EffectsOffSymbols::name(symbol);
    }
    if let NodeKind::Repeat(r) = &mut n.kind
        && let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut r.kind
        && grid.distorted
    {
        // The copies are laid out as before, and no effect of the boundary distorts them. Copies that are not distorted
        // are laid out in the outline that is stored here.
        grid.boundary_distortion = None;
    }
    without_patterns(&mut n);
    for c in n.children_mut().into_iter().flatten() {
        *c = Arc::new(with_effects_off(c, off));
    }
    n
}

/// Puts solid black in the place of a pattern.
fn without_pattern(paint: &mut vectorcraft_color::Paint) {
    use vectorcraft_color::{Color, Paint};

    if matches!(paint, Paint::Pattern { .. }) {
        *paint = Paint::solid(Color::BLACK);
    }
}

/// Puts solid black in the place of the patterns of `n` itself, and of those that it gives the art of its symbol.
fn without_patterns(n: &mut Node) {
    vectorcraft_doc::swatches::node_paints_mut(n).for_each(without_pattern);
    if let Some(extras) = n.extras_if_any() {
        extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten().for_each(without_pattern);
    }
}

/// Puts solid black in the place of the patterns in `doc` that nothing shows, because a 3D effect draws the base color
/// of its material there ([`draws_base_color`](vectorcraft_render::effects::draws_base_color)). The patterns in the art
/// of a symbol stay, also when a 3D effect draws that art.
fn without_covered_patterns(doc: &mut Document) {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    use vectorcraft_render::effects::draws_base_color;

    fn cover(n: &mut Node) {
        without_patterns(n);
        for c in n.children_mut().into_iter().flatten() {
            cover(Arc::make_mut(c));
        }
    }

    if doc.patterns.is_empty() {
        return;
    }
    let from = doc.clone();
    let is_pattern = |paint: &Paint| matches!(paint, Paint::Pattern { .. });
    let has_pattern = |n: &Node| node_paints(n).chain(override_paints(n)).any(is_pattern);
    let holds_pattern = |n: &Node| n.try_walk(&mut |c| if has_pattern(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break();
    let covers_item = |n: &Node, item: &AppearanceItem| is_pattern(item.paint()) && draws_base_color(&from, n, Some(item));
    let covers = |n: &Node| n.appearance.items.iter().any(|item| covers_item(n, item)) || draws_base_color(&from, n, None) && holds_pattern(n);
    doc.edit_nodes_where(covers, |n| {
        if draws_base_color(&from, n, None) {
            cover(n);
            return;
        }
        let covered: Vec<bool> = n.appearance.items.iter().map(|item| covers_item(n, item)).collect();
        for item in n.appearance.items.iter_mut().zip(covered).filter_map(|(item, covered)| covered.then_some(item)) {
            match item {
                AppearanceItem::Fill(fill) => without_pattern(&mut fill.paint),
                AppearanceItem::Stroke(stroke) => without_pattern(&mut stroke.paint),
            }
        }
    });
}

/// `whole` with the [`stored_art`] that the layers of `shown`, the part of it that a picture shows, draw with, in a file
/// that holds `held`. `None` when there is none.
fn with_stored_art(whole: Document, shown: &Document, held: HeldArt) -> Option<Document> {
    let stored = stored_art(shown, held, false);
    (!stored.is_empty()).then(|| with_stored_as_symbols(whole, stored))
}

/// Whether baking the `written` art of `doc` for a vector file leaves an effect incomplete ([`probing_bake`]).
fn bakes_incomplete(doc: &Document, written: vectorcraft_render::effects::WrittenLayers) -> bool {
    probing_bake(|| vectorcraft_render::effects::leaves_effect_incomplete(doc, written))
}

/// What `probe` finds in a bake that is dropped. The counts of strokes that a halftone leaves uncut and of
/// Rasterize images drawn at the resolution around them stay as they are.
fn probing_bake(probe: impl FnOnce() -> bool) -> bool {
    use vectorcraft_render::addons::halftone::{restore_uncut_strokes, uncut_strokes};

    let count = uncut_strokes();
    let incomplete = vectorcraft_render::without_rasterize_band_fallbacks(probe);
    restore_uncut_strokes(count);
    incomplete
}

/// [`shows_incomplete_effect`] for the art `shown` of `doc`, whose placed files have their brushes in it.
pub(super) fn loses_effect_in(doc: &Document, shown: &Document, held: HeldArt) -> bool {
    use vectorcraft_render::addons::halftone::{restore_uncut_strokes, uncut_strokes};
    use vectorcraft_render::effects::WrittenLayers;

    let count = uncut_strokes();
    let shown = &{
        let mut art = shown.clone();
        without_covered_patterns(&mut art);
        art
    };
    // `shown` has only the art to check, so all of it is baked, but for the layers that do not print in the
    // symbols of a file that leaves them out. The other art is baked as the file holds it.
    let all = WrittenLayers { hidden: true, non_printing: held.non_printing, hidden_objects: true, masks: held.masks, tiles: held.tiles };
    let shows = bakes_incomplete(shown, all) || shows_incomplete_resource(doc, shown, held, all) || loses_effect_after_other_art(doc, shown, held);
    restore_uncut_strokes(count);
    shows
}

/// Checks whether the export shows incomplete placed files or pattern tiles, or loses clipping copies
/// when the full document exceeds a clipping limit.
fn shows_incomplete_resource(doc: &Document, shown: &Document, held: HeldArt, all: vectorcraft_render::effects::WrittenLayers) -> bool {
    use vectorcraft_render::effects::{drawn_files, drawn_patterns, resources_left_incomplete};

    let painted = if held.tiles { drawn_patterns(shown, held.masks) } else { HashSet::new() };
    let placed = drawn_files(shown, all);
    if painted.is_empty() && placed.is_empty() && !doc.any_node(|n| n.clips() || matches!(n.kind, NodeKind::PlacedDocument(_))) {
        return false;
    }
    let probe = |d, written| vectorcraft_render::without_rasterize_band_fallbacks(|| resources_left_incomplete(d, written));
    let left = probe(doc, held.written_layers());
    if !painted.is_disjoint(&left.patterns) || !placed.is_disjoint(&left.files) {
        return true;
    }
    if left.clip_repeats.passed || left.file_clips.passed {
        let visible = probe(shown, all);
        return left.clip_repeats.passed && visible.clip_repeats.made || left.file_clips.passed && visible.file_clips.made;
    }
    false
}

/// Whether preparing the raster effects of the artwork that reaches any of `regions`, with only
/// the symbols and patterns that artwork uses, makes an image over `regions` that holds a
/// Rasterize image drawn at the resolution of the drawing around it ([`band_fallback_over`]). An
/// empty region list checks the whole document.
pub(crate) fn rasterize_band_fallback_over(doc: &Document, regions: &[craft_geom::Rect]) -> bool {
    band_fallback_over(doc, regions, regions, HiddenArtwork::Omitted, None, crate::cmd::rasterfx::flatten_raster_effects)
}

/// Whether `prepare`, given the artwork of `doc` that reaches any of `prepare_regions` with only the
/// symbols and patterns that artwork uses, draws a Rasterize image at the resolution of the
/// drawing around it that the export writes. `prepare` returns the prepared document, `None` when
/// it changes nothing. A fallback counts when an image that holds it
/// ([`vectorcraft_render::holds_band_fallback`]) is in the art of that document over `regions`
/// ([`art_over_any`]) that `hidden` lets the file hold, in its layers or in the symbols and
/// patterns that art uses, and also when it was drawn outside the images that preparation makes.
/// Its fallbacks are not added to the thread's count. Each empty region list means the whole
/// document. When `regions` is empty and that artwork is `drew_fallback`, a document whose
/// preparation already drew one, the answer is yes without preparing it again.
pub(super) fn band_fallback_over(
    doc: &Document,
    prepare_regions: &[craft_geom::Rect],
    regions: &[craft_geom::Rect],
    hidden: HiddenArtwork,
    drew_fallback: Option<&Document>,
    prepare: impl FnOnce(&Document) -> Option<Document>,
) -> bool {
    let artwork = raster_art_over_any(doc, prepare_regions);
    let used = without_unused_resources(&artwork, hidden);
    let artwork = used.as_ref().unwrap_or(&*artwork);
    if regions.is_empty()
        && drew_fallback.is_some_and(|d| d.layers == artwork.layers && d.symbols == artwork.symbols && d.patterns == artwork.patterns)
    {
        return true;
    }
    vectorcraft_render::with_band_fallback_images(|| {
        vectorcraft_render::without_rasterize_band_fallbacks(|| {
            let before = vectorcraft_render::rasterize_band_fallbacks();
            let prepared = without_lobe_fallback(|| prepare(artwork));
            let drawn = vectorcraft_render::rasterize_band_fallbacks().wrapping_sub(before);
            drawn != 0 && (drawn != vectorcraft_render::band_fallbacks_given() || prepared.is_none_or(|p| writes_band_fallback(&p, regions, hidden)))
        })
    })
}

/// Whether the art of `prepared` over `regions` (all of it when there is none) that `hidden` lets
/// the file hold, or a symbol or pattern that art uses, holds an image with a Rasterize band
/// fallback ([`vectorcraft_render::holds_band_fallback`]). Also yes when such an image is absent
/// from all layers, symbols and patterns of `prepared` and was not drawn into another image
/// ([`vectorcraft_render::band_fallback_image_lost`]).
fn writes_band_fallback(prepared: &Document, regions: &[craft_geom::Rect], hidden: HiddenArtwork) -> bool {
    if vectorcraft_render::band_fallback_image_lost(&image_bytes(prepared).iter().map(Arc::as_ptr).collect()) {
        return true;
    }
    let mut over = if regions.is_empty() { prepared.clone() } else { art_over_any(prepared, regions) };
    over.layers = over.layers.iter().filter_map(|node| resource_reference_art(node, hidden)).collect();
    let used = without_unused_resources(&over, hidden);
    image_bytes(used.as_ref().unwrap_or(&over)).iter().any(vectorcraft_render::holds_band_fallback)
}

/// `node` without transparent objects or members of plain groups and layers that miss the written
/// area. `expand` places live copies and the art of symbol instances before filtering them, given how
/// deep in the art they are. Leading construction inputs stay, and enabled opacity mask art keeps its
/// own coordinate space. Disabled masks are dropped.
fn blend_reference_art(node: &Arc<Node>, reaches: &dyn Fn(&Node) -> bool, expand: ExpandAt<'_>) -> Option<Arc<Node>> {
    blend_reference_art_at(node, 0, reaches, expand)
}

/// What [`blend_reference_art`] shows in place of an object at a depth in the art.
type ExpandAt<'a> = &'a mut dyn FnMut(&Node, usize) -> Option<Node>;

/// [`blend_reference_art`] for `node`, which is `depth` levels deep in the art.
fn blend_reference_art_at(node: &Arc<Node>, depth: usize, reaches: &dyn Fn(&Node) -> bool, expand: ExpandAt<'_>) -> Option<Arc<Node>> {
    if node.opacity <= 0.0 {
        return None;
    }
    let mut kept = expand(node, depth).map_or_else(|| node.clone(), Arc::new);
    if matches!(kept.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
        && kept.appearance.items.is_empty()
        && !kept.appearance.effects.iter().any(|effect| effect.visible)
    {
        let children = kept.children()?;
        let leading = kept.clips() || kept.editing_children().len() < children.len();
        let filtered: Vec<_> = children
            .iter()
            .enumerate()
            .filter_map(|(i, child)| {
                if leading && i == 0 {
                    Some(child.clone())
                } else if reaches(child) {
                    blend_reference_art_at(child, depth + 1, reaches, expand)
                } else {
                    None
                }
            })
            .collect();
        if filtered.len() != children.len() || filtered.iter().zip(children).any(|(a, b)| !Arc::ptr_eq(a, b)) {
            *Arc::make_mut(&mut kept).children_mut()? = filtered;
        }
    }
    if let Some(mask) = &kept.extras().mask {
        let art = if mask.disabled { None } else { blend_reference_art(&mask.art, &|_| true, &mut |_, _| None) };
        if art.as_ref().is_none_or(|art| !Arc::ptr_eq(art, &mask.art)) {
            let mask = art.map(|art| {
                let mut mask = mask.clone();
                mask.art = art;
                mask
            });
            Arc::make_mut(&mut kept).extras_mut().mask = mask;
        }
    }
    Some(kept)
}

/// Places the art of symbol instances, so that the objects in it are found where they lie.
struct PlacedInstances<'a> {
    doc: &'a Document,
    /// Quick boxes of `doc`, which find a symbol and measure it for its 9-slice guides once.
    symbols: SymbolBoxes<'a>,
    /// Whether the art of a symbol is worth placing.
    wanted: &'a dyn Fn(&Node) -> bool,
    /// The number of objects in the art of each symbol looked at, `None` for art not worth placing.
    known: HashMap<String, Option<u64>>,
    /// How many more objects can be placed, of [`PlacedInstances::MOST`].
    left: u64,
}

impl<'a> PlacedInstances<'a> {
    fn new(doc: &'a Document, wanted: &'a dyn Fn(&Node) -> bool) -> Self {
        Self { doc, symbols: doc.symbol_boxes().quick(), wanted, known: HashMap::new(), left: Self::MOST }
    }

    /// The most objects placed in one search.
    const MOST: u64 = 200_000;

    /// The group of art that `n`, an instance of `symbol` placed by `xf`, draws, with the opacity mask of
    /// `n`. `None` leaves `n` as it is: when the art is not wanted, when `n` has visible effects, and when
    /// the art is too deep (`depth` counts the levels around `n`) or has too many objects.
    fn place(&mut self, n: &Node, symbol: &str, xf: craft_geom::Affine, depth: usize) -> Option<Node> {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH || n.appearance.effects.iter().any(|effect| effect.visible) {
            return None;
        }
        let art = &self.symbols.symbol(symbol)?.art;
        let count = match self.known.get(symbol) {
            Some(count) => *count,
            None => {
                // The predicate also follows each use of shared opacity mask art.
                let count = placement_count(art, Self::MOST).filter(|_| (self.wanted)(art));
                self.known.insert(symbol.to_owned(), count);
                count
            }
        };
        self.left = self.left.checked_sub(count?)?;
        let art = vectorcraft_doc::symbol_overrides::instance_art(art, n);
        let left = &mut self.left;
        let reserve = |pieces: u64| {
            let fits = pieces <= *left;
            *left -= if fits { pieces } else { 0 };
            fits
        };
        let placed = self.doc.place_symbol_art_with(&self.symbols, symbol, &art, xf, reserve)?;
        Some(Node::group(n.id, vec![Arc::new(placed)]).with_mask(n.extras().mask.clone()))
    }
}

/// `doc` with the art that each instance draws of a symbol in which `wants` holds for an object, or of one that
/// shows such a symbol. An instance that changes the paints, stroke weights, opacity, size or angle of that art
/// becomes an instance of a symbol made of the art as it draws it, which it only moves. Instances that draw the
/// same art share that symbol. An instance past the limits of [`PlacedInstances`] keeps its symbol, and so does an
/// inline graphic of type, whatever its size.
fn with_art_of_instances(doc: &Document, wants: impl Fn(&Node) -> bool) -> Document {
    use craft_geom::Affine;

    let holds = |art: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found = found || wants(n));
        found
    };
    let users = ArtUsers::of(doc, holds);
    let wanted = |art: &Node| holds(art) || users.includes(art);
    let symbols: HashSet<&str> = doc.symbols.iter().filter(|s| wanted(&s.art)).map(|s| s.name.as_str()).collect();
    let mut drawn = doc.clone();
    if symbols.is_empty() {
        return drawn;
    }
    let changed = |n: &Node| {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return false };
        let repaints = !n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some();
        symbols.contains(symbol.as_str()) && (repaints || n.art_stroke_scale() != 1.0 || xf.as_coeffs()[..4] != [1.0, 0.0, 0.0, 1.0])
    };
    // In art placed from the symbols of `doc`, each instance has the changes of the instances around it too.
    let mut instances = PlacedInstances::new(doc, &wanted);
    let existing: HashSet<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    let mut shared: HashMap<String, String> = HashMap::new();
    for depth in 0..vectorcraft_doc::depth::MAX_DEPTH {
        let mut made = vec![];
        drawn.edit_nodes_where(changed, |n| {
            let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return };
            let [a, b, c, d, x, y] = xf.as_coeffs();
            let linear = Affine::new([a, b, c, d, 0.0, 0.0]);
            // An instance with what changes the art. The fill of `n`, which stains solid paints and leaves them
            // solid, stays on `n`.
            let mut look = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.clone(), xf: linear });
            let (own, mut extras) = (n.extras(), look.extras_mut());
            extras.symbol_overrides = own.symbol_overrides.clone();
            extras.repeater_color = own.repeater_color.clone();
            extras.art_stroke_scale = own.art_stroke_scale;
            drop(extras);
            let Ok(key) = serde_json::to_string(&look) else { return };
            let name = if let Some(name) = shared.get(&key) {
                name.clone()
            } else {
                let Some(art) = instances.place(&look, symbol, linear, depth).and_then(|group| group.children()?.first().cloned()) else {
                    return;
                };
                let mut name = format!("\0{}", shared.len());
                while existing.contains(name.as_str()) {
                    name.insert(0, '\0');
                }
                shared.insert(key, name.clone());
                made.push(Symbol { name: name.clone(), art, dynamic: false });
                name
            };
            n.kind = NodeKind::SymbolInstance { symbol: name, xf: Affine::translate((x, y)) };
            let mut extras = n.extras_mut();
            extras.symbol_overrides.clear();
            extras.repeater_color = None;
            extras.art_stroke_scale = None;
        });
        if made.is_empty() {
            break;
        }
        drawn.symbols.extend(made);
    }
    drawn
}

/// Counts each visit to an object, including ruler guides and each use of shared opacity mask art.
/// Returns `None` as soon as another visit exceeds `limit`.
fn placement_count(art: &Node, limit: u64) -> Option<u64> {
    let mut left = limit.checked_sub(1)?;
    if let Some(mask) = &art.extras().mask {
        left -= placement_count(&mask.art, left)?;
    }
    for child in art.children().into_iter().flatten() {
        left -= placement_count(child, left)?;
    }
    Some(limit - left)
}

/// Whether the art of `prepared` over `regions` (all of it when there is none) that `hidden` lets
/// the file hold, or a symbol or pattern that art uses, holds one of the images `lost`, which lose a
/// blend mode ([`crate::cmd::rasterfx::BLENDS_LOST`]). The art of a symbol instance counts where the
/// instance places it.
pub(crate) fn writes_blend_loss(
    prepared: &Document,
    regions: &[craft_geom::Rect],
    hidden: HiddenArtwork,
    lost: &crate::cmd::rasterfx::BlendLosses,
) -> bool {
    if lost.is_empty() {
        return false;
    }
    let lost: HashSet<_> = lost.values().map(Arc::as_ptr).collect();
    let is_lost = |bytes: &Arc<Vec<u8>>| lost.contains(&Arc::as_ptr(bytes));
    let holds_lost = |node: &Node| {
        let mut matches = &is_lost;
        node_image_bytes_match(prepared, node, None, &mut matches)
    };
    let symbols = (!regions.is_empty()).then(|| prepared.symbol_boxes());
    let reaches = |n: &Node| {
        symbols.as_ref().is_none_or(|symbols| {
            vectorcraft_render::drawn_bounds_with(symbols, n).is_none_or(|bounds| regions.iter().any(|region| bounds.overlaps(region.abs())))
        })
    };
    let users = OnceCell::new();
    let may_use_lost = |node: &Node| users.get_or_init(|| ArtUsers::of(prepared, holds_lost)).includes(node);
    let mut left = MAX_GENERATED;
    let shows_lost = |art: &Node| holds_lost(art) || may_use_lost(art);
    let mut instances = (!regions.is_empty()).then(|| PlacedInstances::new(prepared, &shows_lost));
    let mut expand = |node: &Node, depth: usize| {
        if let NodeKind::SymbolInstance { symbol, xf } = &node.kind {
            return instances.as_mut()?.place(node, symbol, *xf, depth);
        }
        if !regions.is_empty()
            && left > 0
            && matches!(node.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. })
            && !node.appearance.effects.iter().any(|effect| effect.visible)
            && (holds_lost(node) || may_use_lost(node))
        {
            expanded_live_group_charged(Some(prepared), node, &mut left).map(|(group, _)| group)
        } else {
            None
        }
    };
    let mut over = if regions.is_empty() { prepared.clone() } else { art_over_any(prepared, regions) };
    over.keep_inline_sizes_of(prepared);
    let layer_art = |node: &Arc<Node>| resource_reference_art(node, hidden).and_then(|n| blend_reference_art(&n, &reaches, &mut expand));
    over.layers = over.layers.iter().filter_map(layer_art).collect();
    for symbol in &mut over.symbols {
        symbol.art = blend_reference_art(&symbol.art, &|_| true, &mut |_, _| None).unwrap_or_else(|| Arc::new(Node::group(symbol.art.id, vec![])));
    }
    for pattern in &mut over.patterns {
        pattern.art = pattern.art.iter().filter_map(|node| blend_reference_art(node, &|_| true, &mut |_, _| None)).collect();
    }
    retain_art_symbols_and_patterns(&mut over);
    let filter: Option<&dyn Fn(&Node) -> bool> = if regions.is_empty() { None } else { Some(&reaches) };
    any_image_bytes_with_layer_filter(&over, filter, is_lost)
}

/// The encoded bytes of the images in the layers, symbols and patterns of `doc`, opacity masks
/// included.
pub(super) fn image_bytes(doc: &Document) -> Vec<Arc<Vec<u8>>> {
    let mut bytes = vec![];
    any_image_bytes_with_layer_filter(doc, None, |image| {
        bytes.push(image.clone());
        false
    });
    bytes
}

/// Whether any image matches, with `layer_image` filtering images that draw in place outside masks.
fn any_image_bytes_with_layer_filter(
    doc: &Document,
    layer_image: Option<&dyn Fn(&Node) -> bool>,
    mut matches: impl FnMut(&Arc<Vec<u8>>) -> bool,
) -> bool {
    doc.layers.iter().any(|n| node_image_bytes_match(doc, n, layer_image, &mut matches))
        || doc.symbols.iter().any(|s| node_image_bytes_match(doc, &s.art, None, &mut matches))
        || doc.patterns.iter().flat_map(|p| &p.art).any(|n| node_image_bytes_match(doc, n, None, &mut matches))
}

fn node_image_bytes_match(doc: &Document, n: &Node, filter: Option<&dyn Fn(&Node) -> bool>, matches: &mut dyn FnMut(&Arc<Vec<u8>>) -> bool) -> bool {
    if let NodeKind::Image(im) = &n.kind
        && filter.is_none_or(|filter| filter(n))
        && let Some(blob) = doc.image_blob(im)
        && matches(&blob.bytes)
    {
        return true;
    }
    let in_place = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && !n.appearance.effects.iter().any(|effect| effect.visible);
    let members = filter.filter(|_| in_place);
    n.extras().mask.as_ref().is_some_and(|m| node_image_bytes_match(doc, &m.art, None, matches))
        || n.children().into_iter().flatten().any(|child| node_image_bytes_match(doc, child, members, matches))
}

/// Runs `prepare`, which prepares the raster effects of `prepared`, without adding its Rasterize
/// band fallbacks to the thread's count, and returns its result with
/// [`RASTERIZE_BAND_FALLBACK`](crate::cmd::rasterfx::RASTERIZE_BAND_FALLBACK) when it drew one and
/// `check`, given the art of `written` that its files hold, draws one in an image they write
/// ([`band_fallback_over`]). `check` returns the document it prepared, as the files would hold it.
/// `written` is the art before preparation that the files can show and `regions` the areas they
/// show. When there is no region and that art is all of `prepared`, `check` does not run. When
/// `shared` returns the flattener's lowest resolution (the flattener draws overlapping objects
/// into one image, with one work allowance) and whether it leaves out all layers at 0% opacity,
/// `check` is given the art over [`with_overlapping_art`]'s areas instead (the whole document if
/// that list is empty), and its prepared images are checked over `regions`. The notes of
/// [`contour_warnings_over`], or with a flattener [`flattened_contour_warnings_over`], follow when
/// `prepare` drew a contour gradient that calls for one. What `check` draws counts no cut brush stroke.
/// Writers that prepare the raster effects of more art than they write use it to warn only about
/// the art they write.
pub(super) fn with_band_warning_over<R>(
    prepared: &Document,
    written: &Document,
    regions: &[craft_geom::Rect],
    hidden: HiddenArtwork,
    prepare: impl FnOnce() -> R,
    shared: impl FnOnce(&R) -> Option<(f64, bool)>,
    check: impl Fn(&Document) -> Option<Document>,
) -> (R, Vec<&'static str>) {
    use crate::cmd::rasterfx::{RASTERIZE_BAND_FALLBACK, contour_counts, contour_warnings};

    let contours = contour_counts();
    let (out, drew) = vectorcraft_render::without_rasterize_band_fallbacks(|| {
        let before = vectorcraft_render::rasterize_band_fallbacks();
        let out = prepare();
        (out, vectorcraft_render::rasterize_band_fallbacks() != before)
    });
    let drew_contours = contour_warnings(contours).next().is_some();
    let mut warnings = vec![];
    if !drew && !drew_contours {
        return (out, warnings);
    }
    let shared = shared(&out);
    // `check` can draw art that only overlaps the art over the regions.
    vectorcraft_brush::without_counting_cuts(|| {
        if drew {
            let prepare_regions = shared.map_or_else(|| regions.to_vec(), |(ppi, omits)| with_overlapping_art(written, regions, ppi, omits));
            if band_fallback_over(written, &prepare_regions, regions, hidden, Some(prepared), &check) {
                warnings.push(RASTERIZE_BAND_FALLBACK);
            }
        }
        if drew_contours {
            warnings.extend(match shared {
                Some(flattener) => flattened_contour_warnings_over(written, regions, flattener, hidden, check),
                None => contour_warnings_over(written, regions, hidden, check),
            });
        }
    });
    (out, warnings)
}

/// What `prepare` returns, which prepares the raster effects of all of `doc`. The brush strokes it cuts at
/// their limit ([`vectorcraft_brush::strokes_cut`]) count only when `again` cuts one too. `again` prepares
/// the art of `doc` whose images can reach any of `regions`, with only the symbols and patterns that art
/// uses, and runs only after a cut. A symbol, or a group with an effect, that reaches a region counts whole.
/// An empty region list means the whole document. `hidden` says which hidden objects the file can hold.
pub(crate) fn counting_cuts_over<R, T>(
    doc: &Document,
    regions: &[craft_geom::Rect],
    hidden: HiddenArtwork,
    prepare: impl FnOnce() -> R,
    again: impl FnOnce(&Document) -> T,
) -> R {
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};

    let before = strokes_cut();
    let out = prepare();
    if strokes_cut() == before || regions.is_empty() {
        return out;
    }
    // The image of an effect goes past what the art paints by this room, 2 pt and part of a pixel.
    let room = doc.raster_effects.add_around + 3.0;
    let near: Vec<_> = regions.iter().map(|r| r.inflate(room, room)).collect();
    // [`raster_art_over_any`] would keep groups with effects and symbol instances wherever they are.
    let artwork = art_over_any(doc, &near);
    let used = without_unused_resources(&artwork, hidden);
    restore_strokes_cut(before);
    vectorcraft_render::without_rasterize_band_fallbacks(|| without_lobe_fallback(|| again(used.as_ref().unwrap_or(&artwork))));
    out
}

/// The notes for the contour gradients that `prepare` draws into images with their first stop or at a
/// lower resolution ([`contour_warnings`](crate::cmd::rasterfx::contour_warnings)). `prepare` gets the
/// art of `doc` that reaches any of `regions` (all of it when there is none), with only the symbols
/// and patterns that art uses. A clipping group or a symbol instance that is kept whole can give the
/// note for a part of it outside the regions. The warnings of the writers cover the gradients they
/// write themselves.
pub(crate) fn contour_warnings_over(
    doc: &Document,
    regions: &[craft_geom::Rect],
    hidden: HiddenArtwork,
    prepare: impl FnOnce(&Document) -> Option<Document>,
) -> Vec<&'static str> {
    let artwork = raster_art_over_any(doc, regions);
    let used = without_unused_resources(&artwork, hidden);
    let artwork = used.as_ref().unwrap_or(&*artwork);
    let before = crate::cmd::rasterfx::contour_counts();
    vectorcraft_render::without_rasterize_band_fallbacks(|| without_lobe_fallback(|| prepare(artwork)));
    crate::cmd::rasterfx::contour_warnings(before).collect()
}

/// [`contour_warnings_over`] for the flattener, whose lowest resolution is `ppi` and which leaves out
/// all layers at 0% opacity with `omits_clear`. It draws the art that overlaps into one image, so art
/// beside a region can turn a gradient that reaches the region into an
/// image, and `prepare` gets that art too ([`with_overlapping_art`]), but not for art in the layers that
/// draws nothing. Without a contour gradient in the
/// art that reaches the regions there is no note. With one, a gradient beside the regions that art over
/// them overlaps can give the note.
pub(crate) fn flattened_contour_warnings_over(
    doc: &Document,
    regions: &[craft_geom::Rect],
    (ppi, omits_clear): (f64, bool),
    hidden: HiddenArtwork,
    prepare: impl FnOnce(&Document) -> Option<Document>,
) -> Vec<&'static str> {
    if !regions.is_empty() && !holds_contour(&raster_art_over_any(doc, regions), hidden) {
        return vec![];
    }
    let areas = with_overlapping_art(&crate::cmd::flatten::without_clear_art(doc), regions, ppi, omits_clear);
    contour_warnings_over(doc, &areas, hidden, prepare)
}

/// Whether the art of `doc`, a symbol or pattern that it uses, or a brush can hold a contour gradient.
/// True when the document can't be written out to look.
fn holds_contour(doc: &Document, hidden: HiddenArtwork) -> bool {
    let mut used = without_unused_resources(doc, hidden).unwrap_or_else(|| doc.clone());
    // Swatches draw nothing: the art that uses one holds its paint.
    used.swatches = Default::default();
    used.swatch_groups = Default::default();
    serde_json::to_string(&used).map_or(true, |text| text.contains("\"Contour\""))
}

/// `regions` followed by one box per region, grown until the art reaching that region and its
/// box draws nothing outside the box. Measures whole objects and their brush art with a 1 pt antialiasing margin;
/// groups, and layers with their own appearance or transparency, count whole. Layers at the top of
/// the document at 0% opacity count only if they knock out art and `omits_clear` is false.
/// Each area reaches one flattener pixel further at `ppi`, as the flattener's images do. An empty list
/// means the whole document when any region does not settle after 16 rounds, or when `regions` is empty.
fn with_overlapping_art(doc: &Document, regions: &[craft_geom::Rect], ppi: f64, omits_clear: bool) -> Vec<craft_geom::Rect> {
    if regions.is_empty() {
        return vec![];
    }
    // Matches the flattener's antialiasing margin.
    const ANTIALIASING_MARGIN: f64 = 1.0;
    let mut areas = regions.to_vec();
    let symbols = doc.symbol_boxes();
    let bounds = doc.layers.iter().filter(|l| l.visible).filter_map(|l| vectorcraft_render::drawn_bounds_with(&symbols, l)).reduce(|a, b| a.union(b));
    let Some(bounds) = bounds else { return areas };
    let margin = 1.0 / crate::cmd::flatten::raster_scale(bounds, ppi);
    let boxes = vectorcraft_render::drawn_bounds_with_brush_art_each(&symbols, |measure| {
        let knocks = doc.layers_in_knockout_page();
        let draws = |l: &&Arc<Node>| !vectorcraft_flatten::draws_nothing(l, !omits_clear && knocks(l.id));
        let mut objects: Vec<_> = doc.layers.iter().filter(draws).map(AsRef::as_ref).collect();
        let mut boxes = vec![];
        while let Some(node) = objects.pop() {
            if !node.visible {
                continue;
            }
            let whole = vectorcraft_render::effects::has_container_appearance(node) || node.shows_own_transparency();
            if matches!(node.kind, NodeKind::Layer { .. }) && !whole {
                objects.extend(node.children().into_iter().flatten().map(AsRef::as_ref));
            } else if let Some(bounds) = measure(node) {
                boxes.push(bounds.inflate(ANTIALIASING_MARGIN, ANTIALIASING_MARGIN));
            }
        }
        boxes
    });
    for region in regions {
        let mut grown = vec![region.inflate(margin, margin)];
        let mut settled = false;
        for _ in 0..16 {
            let drawn = boxes.iter().copied().filter(|b| grown.iter().any(|r| b.overlaps(*r))).reduce(|a, b| a.union(b));
            let Some(drawn) = drawn else {
                settled = true;
                break;
            };
            let drawn = drawn.inflate(margin, margin);
            if grown.len() > 1 && grown.last().is_some_and(|last| last.contains_rect(drawn)) {
                settled = true;
                break;
            }
            grown.truncate(1);
            grown.push(drawn);
        }
        if !settled {
            return vec![];
        }
        areas.push(grown.last().copied().unwrap_or(*region));
    }
    areas
}

#[test]
fn flatten_warning_overlap_keeps_whole_groups_and_both_margins() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    let mut rectangle = |x: f64| {
        Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(x, 2.0, x + 2.0, 8.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        )
    };
    // The near member is 1.75 pt beyond the artboard. Both the antialiasing margin and the
    // 1 pt flattener pixel must be considered before the whole group can contribute.
    let near = Arc::new(rectangle(11.75));
    let far = Arc::new(rectangle(40.0));
    let unrelated = rectangle(80.0);
    let group = Node::group(doc.alloc_id(), vec![near, far]);
    doc.insert(Some(layer), 0, group).unwrap();
    doc.insert(Some(layer), 1, unrelated).unwrap();

    let region = Rect::new(0.0, 0.0, 10.0, 10.0);
    let areas = with_overlapping_art(&doc, &[region], 72.0, true);
    assert_eq!(areas, vec![region, Rect::new(9.75, 0.0, 44.0, 10.0)]);

    // At 144 ppi the smaller flattener pixel reaches only 0.5 pt beyond the artboard. The group
    // does not overlap (its antialiasing box starts at 10.75 pt).
    let areas = with_overlapping_art(&doc, &[region], 144.0, true);
    assert_eq!(areas, vec![region, region.inflate(0.5, 0.5)]);

    // The flattener draws the art of a layer with its own opacity as one object too.
    let far_layer = Node::layer(doc.alloc_id(), "Unrelated", vectorcraft_doc::LayerColor::Preset(1));
    doc.layers.push(Arc::new(far_layer));
    let dimmed = Arc::make_mut(&mut doc.layers[0]);
    let mut members = std::mem::take(dimmed.children_mut().unwrap());
    let unrelated = members.pop().unwrap();
    *dimmed.children_mut().unwrap() = members[0].children().unwrap().clone();
    dimmed.opacity = 0.5;
    Arc::make_mut(&mut doc.layers[1]).children_mut().unwrap().push(unrelated);
    let areas = with_overlapping_art(&doc, &[region], 72.0, true);
    assert_eq!(areas, vec![region, Rect::new(9.75, 0.0, 44.0, 10.0)]);

    // A layer at 0% opacity beside that art widens the area only when the flattener takes it in.
    let bar = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(43.0, 2.0, 60.0, 8.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut clear = Node::layer(doc.alloc_id(), "Clear", vectorcraft_doc::LayerColor::Preset(2));
    clear.children_mut().unwrap().push(Arc::new(bar));
    clear.opacity = 0.0;
    doc.layers.push(Arc::new(clear));
    doc.page_knockout = true;
    for (omits_clear, right) in [(true, 44.0), (false, 62.0)] {
        let areas = with_overlapping_art(&doc, &[region], 72.0, omits_clear);
        assert_eq!(areas, vec![region, Rect::new(9.75, 0.0, right, 10.0)], "{omits_clear}");
    }
}

/// Looking for the art that reaches an exported region counts no cut of a brush stroke outside it.
#[test]
fn flatten_warning_overlap_counts_no_cut_brush_stroke() {
    use craft_geom::Rect;

    let doc = crate::cmd::webexport::scatter_stroke_at_limit();
    // The stroke runs along y = 20.
    let region = Rect::new(0.0, 50.0, 100.0, 100.0);
    let before = vectorcraft_brush::strokes_cut();
    let areas = with_overlapping_art(&doc, &[region], 72.0, true);
    assert_eq!(areas, vec![region, region.inflate(1.0, 1.0)]);
    assert_eq!(vectorcraft_brush::strokes_cut(), before);
}

/// Preparing all of a document counts a cut brush stroke only when the art over the regions has one, and
/// prepares that art only after a cut. The art can be a path, a group with an effect or a symbol with one.
#[test]
fn prepared_brush_cuts_count_over_the_regions_only() {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};
    use vectorcraft_doc::{Appearance, Effect};

    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 1, "y": 1, "blur": 0}), visible: true };
    let (on, off, beside) = (Rect::new(0.0, 0.0, 50.0, 50.0), Rect::new(60.0, 60.0, 90.0, 90.0), Rect::new(55.0, 20.0, 80.0, 40.0));
    let counted = |kind: &str, add_around: f64, regions: &[Rect], cuts: bool| {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects.add_around = add_around;
        let mut square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), Appearance::default_art());
        let id = doc.alloc_id();
        let art = if kind == "path" {
            square.id = id;
            square
        } else {
            let mut group = Node::group(id, vec![Arc::new(square)]);
            group.appearance.effects.push(shadow.clone());
            if kind == "symbol" {
                group.id = doc.alloc_id();
                doc.symbols.push(Symbol { name: "Art".into(), art: Arc::new(group), dynamic: false });
                Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY })
            } else {
                group
            }
        };
        doc.insert(doc.default_layer(), 0, art).unwrap();
        let prepared = std::cell::Cell::new(0);
        let draw = |d: &Document| {
            prepared.set(prepared.get() + 1);
            if cuts && d.node(id).is_some() {
                restore_strokes_cut(strokes_cut() + 1);
            }
        };
        let before = strokes_cut();
        counting_cuts_over(&doc, regions, HiddenArtwork::Omitted, || draw(&doc), draw);
        let cut = strokes_cut() - before;
        restore_strokes_cut(before);
        (cut, prepared.get())
    };
    for kind in ["path", "group", "symbol"] {
        let counts = |regions: &[Rect], cuts: bool| counted(kind, 0.0, regions, cuts);
        assert_eq!([counts(&[on], true), counts(&[off], true), counts(&[], true), counts(&[on], false)], [(1, 2), (0, 2), (1, 1), (0, 1)], "{kind}");
        // The room that Document Raster Effects Settings adds around the art reaches the region.
        assert_eq!([0.0, 20.0].map(|add_around| counted(kind, add_around, &[beside], true)), [(0, 2), (1, 2)], "{kind}");
    }
}

/// Drawing the art over the regions again, to tell whether a warning is for it, counts no cut brush stroke.
#[test]
fn checking_an_export_warning_counts_no_cut_brush_stroke() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};
    use vectorcraft_color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect};

    let mut doc = Document::new(200.0, 200.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let contour = Some(ContourGradient { distance: 80.0, ..Default::default() });
    let paint = GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
    let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
    let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), look);
    let params = json!({"useDocumentResolution": false, "resolution": 72});
    art.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    doc.insert(doc.default_layer(), 0, art).unwrap();

    let before = strokes_cut();
    let checks = std::cell::Cell::new(0);
    let flatten = crate::cmd::rasterfx::flatten_raster_effects;
    let check = |art: &Document| {
        checks.set(checks.get() + 1);
        restore_strokes_cut(strokes_cut() + 1);
        flatten(art)
    };
    let regions = [doc.artboards[0].rect];
    let (_, warnings) = vectorcraft_render::with_contour_work_limit(1 << 14, || {
        with_band_warning_over(&doc, &doc, &regions, HiddenArtwork::Omitted, || flatten(&doc), |_| None, check)
    });
    assert_eq!(warnings, [vectorcraft_render::effects::contour::ContourRaster::REDUCED_WARNING]);
    assert_eq!((checks.get(), strokes_cut() - before), (1, 0));
}

/// A file of one artboard reports a cut brush stroke with a raster effect only when it is on that
/// artboard, though some writers prepare the effects of the whole document.
#[test]
fn files_of_one_artboard_report_only_its_cut_brush_strokes_with_effects() {
    use craft_geom::Rect;
    use vectorcraft_doc::Effect;

    // The stroke is on the first artboard.
    let mut doc = crate::cmd::webexport::scatter_stroke_at_limit();
    doc.raster_effects_ppi = 72.0;
    let mut second = doc.artboards[0].clone();
    second.id += 1;
    second.rect = Rect::new(700.0, 0.0, 800.0, 100.0);
    doc.artboards.push(second);
    let layer = Arc::make_mut(&mut doc.layers[0]);
    let stroke = Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
    stroke.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });

    for (format, options) in [
        ("pdf", json!({})),
        ("pdf", json!({"compatibility": "1.3"})),
        ("eps", json!({"previewFormat": "none", "thumbnails": false})),
        ("emf", json!({})),
        ("svg", json!({"preserveEditing": false})),
        ("png", json!({})),
        ("psd", json!({})),
    ] {
        let reports = [0, 1].map(|artboard| {
            let mut params = options.clone();
            params["artboard"] = json!(artboard);
            let (_, warnings) = super::encode::encode_with_warnings(&doc, format, &params).unwrap();
            warnings.iter().filter(|w| *w == vectorcraft_brush::STROKE_CUT).count()
        });
        assert_eq!(reports, [1, 0], "{format} {options}");
    }
}

#[test]
fn flatten_warning_overlap_includes_brush_art_of_a_clipping_path() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    let mut doc = Document::new(100.0, 100.0);
    let mut brushes = vectorcraft_brush::library(&doc);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(brush)) =
        brushes.iter_mut().find(|brush| brush.name == "3 pt. Round").map(|brush| &mut brush.kind)
    else {
        panic!("missing round calligraphic brush");
    };
    brush.size = 20.0;
    vectorcraft_brush::store(&mut doc, &brushes);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(16.0, 20.0, 30.0, 60.0)), appearance);
    let member = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(8.0, 24.0, 28.0, 56.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(member)], clip: true });
    doc.insert(doc.default_layer(), 0, group).unwrap();

    let region = Rect::new(0.0, 0.0, 10.0, 100.0);
    let areas = with_overlapping_art(&doc, &[region], 72.0, true);
    let [_, grown] = areas.as_slice() else { panic!("one expanded region: {areas:?}") };
    assert!(grown.x0 < region.x1 && grown.x1 > 35.0, "{grown:?}");
}

/// The source for a cropped export's preparation. When trimming can report a fallback, avoid
/// preparing objects outside its output regions. An empty region list means the whole document.
pub(super) fn trim_export_source<'a>(doc: &'a Document, regions: &[craft_geom::Rect]) -> Cow<'a, Document> {
    trim_source(doc, regions, false)
}

/// PDF generates raster-effect images after this crop. Keep any source whose
/// prepared image can reach a selected page, including the image's extra padding.
pub(super) fn trim_raster_export_source<'a>(doc: &'a Document, regions: &[craft_geom::Rect]) -> Cow<'a, Document> {
    trim_source(doc, regions, true)
}

#[derive(Clone, Copy)]
enum ArtboardCrop {
    Artwork,
    Shown {
        /// Whether opacity masks are drawn and can hide the objects that have them.
        masked: bool,
        elsewhere: MembersElsewhere,
    },
    BeforeRasterEffects {
        raster_symbols: bool,
    },
}

/// What becomes of the members that the effects of a group or layer draw outside the regions.
#[derive(Clone, Copy)]
enum MembersElsewhere {
    /// They stay as they are.
    Whole,
    /// Those that can have 3D effects in Rendered mode come out of the group.
    FacesOut,
    /// They stay without their own effects, patterns and brushes, so that the effects of the group still have all the
    /// members.
    EffectsOff,
}

fn trim_source<'a>(doc: &'a Document, regions: &[craft_geom::Rect], prepare_raster_effects: bool) -> Cow<'a, Document> {
    if regions.is_empty() || !trims_inner_lobes() {
        return Cow::Borrowed(doc);
    }
    if prepare_raster_effects { raster_art_over_any(doc, regions) } else { Cow::Owned(art_over_any(doc, regions)) }
}

/// The parts of `regions` inside the clipping path's bounds. Plain paths and compound paths use
/// their visual bounds. Other clips use the bounds of the outline the PDF writer clips to.
/// An empty result means the clip shows no members in `regions`. [`ClipRegion`] tells what its shape leaves out besides.
fn clipped_regions(clip: &Node, symbols: &SymbolBoxes, regions: &[craft_geom::Rect]) -> Vec<craft_geom::Rect> {
    let mut plain = true;
    clip.walk(&mut |n| {
        let look = &n.appearance;
        plain &= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && look.effects.is_empty()
            && look.items.iter().all(|i| i.effects().is_empty());
    });
    let shape = if plain {
        clip.visual_bounds_with(symbols)
    } else {
        // `None` for an outline without segments, whose bounding box would be a point at the origin.
        vectorcraft_render::effects::clip_outline(clip).and_then(|(outline, _)| craft_geom::path::drawn_curve_bounds(&outline, false))
    };
    let Some(shape) = shape else { return vec![] };
    let meets = |r: &&craft_geom::Rect| shape.x0 <= r.x1 && r.x0 <= shape.x1 && shape.y0 <= r.y1 && r.y0 <= shape.y1;
    regions.iter().filter(meets).map(|r| r.intersect(shape)).collect()
}

/// Keep artwork that reaches any requested export region.
fn art_over_regions(doc: &Document, regions: &[craft_geom::Rect], renderer: &mut vectorcraft_render::Renderer, crop: ArtboardCrop) -> Document {
    use vectorcraft_render::effects::preview::members_map;

    /// The address of a mask's art, and the bits of the corners of the regions it is cropped to.
    type MaskRegions = (*const Node, Vec<[u64; 4]>);
    /// The art of each mask and what is left of it in the regions.
    type KeptMasks = HashMap<MaskRegions, (Arc<Node>, Option<Arc<Node>>)>;

    /// What one search keeps.
    #[derive(Default)]
    struct Search {
        masks: KeptMasks,
        /// The clipping paths around the art being looked at, without those around the object whose mask it is in.
        clips: Vec<ClipRegion>,
        work: ClipWork,
        off: EffectsOffSymbols,
    }
    impl Search {
        /// Whether the clipping paths can show something in `b` in one of `regions`.
        fn shows(&self, b: craft_geom::Rect, regions: &[craft_geom::Rect]) -> bool {
            let meets = |r: &&craft_geom::Rect| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1;
            self.clips.is_empty() || !b.is_finite() || {
                let mut parts = regions.iter().filter(meets).map(|r| r.intersect(b));
                parts.any(|part| self.clips.iter().all(|clip| clip.shows(part, &self.work)))
            }
        }
    }

    fn reaches(
        n: &Arc<Node>,
        symbols: &SymbolBoxes,
        regions: &[craft_geom::Rect],
        renderer: &mut vectorcraft_render::Renderer,
        crop: ArtboardCrop,
    ) -> bool {
        let over = |b: craft_geom::Rect| regions.iter().any(|r| b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1);
        let mut holds_instance = false;
        n.walk(&mut |c| holds_instance |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
        // Measured in boxes of its own, which find symbols through the same index.
        let painted = || holds_instance && vectorcraft_render::painted_bounds_with(&symbols.unmeasured(), n).is_some_and(over);
        // test-lint: allow brush-reach `live` adds the live effects in the brush art
        let reach = vectorcraft_brush::reach_within(symbols, n);
        let brushed = |b: craft_geom::Rect| over(if reach > 0.0 { b.inflate(reach, reach) } else { b });
        // The live effects in brush art can paint past the room measured from the brushes.
        let live = || {
            let past = live_brush_reach(n, symbols);
            past > 0.0 && n.visual_bounds_with(symbols).is_some_and(|b| over(b.inflate(reach + past, reach + past)))
        };
        let prepared = || match crop {
            ArtboardCrop::BeforeRasterEffects { raster_symbols } => {
                crate::cmd::rasterfx::raster_export_reaches(symbols.document(), n, raster_symbols, &over)
            }
            ArtboardCrop::Artwork | ArtboardCrop::Shown { .. } => false,
        };
        // A path or compound path without bounds has no anchors, or its effects leave none, and shows nothing.
        let unmeasured_shows = !(matches!(crop, ArtboardCrop::Shown { .. }) && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
        if matches!(crop, ArtboardCrop::Shown { .. }) && reshaped(n) {
            return renderer.effect_bounds(symbols, n).map_or(unmeasured_shows, brushed) || painted() || live();
        }
        n.visual_bounds_with(symbols).map_or(unmeasured_shows, brushed)
            || renderer.effect_bounds(symbols, n).is_some_and(brushed)
            || painted()
            || prepared()
            || live()
    }
    /// How far the live effects in the brush art of `n` can paint past the room measured from its brushes.
    fn live_brush_reach(n: &Node, symbols: &SymbolBoxes) -> f64 {
        use vectorcraft_render::effects::BrushArtBaker;

        let (brushes, effects) = (vectorcraft_brush::BrushLookup::of(symbols), symbols.kept("effects in brushes", "", BrushArtBaker::default));
        effects.reach(symbols, &brushes, n)
    }
    /// The box around all that [`reaches`] measures of `n`. `None` when its effects leave nothing to measure.
    fn painted_box(n: &Arc<Node>, symbols: &SymbolBoxes, renderer: &mut vectorcraft_render::Renderer) -> Option<craft_geom::Rect> {
        // test-lint: allow brush-reach `live_brush_reach` adds the live effects in the brush art
        let room = vectorcraft_brush::reach_within(symbols, n) + live_brush_reach(n, symbols);
        let drawn = renderer.effect_bounds(symbols, n)?.inflate(room, room);
        let own = if reshaped(n) { None } else { n.visual_bounds_with(symbols).map(|b| b.inflate(room, room)) };
        let placed = vectorcraft_render::painted_bounds_with(&symbols.unmeasured(), n);
        Some([own, placed].into_iter().flatten().fold(drawn, |all, b| all.union(b)))
    }
    /// Whether geometry effects can draw `n` elsewhere than its own bounds. A clip group without effects of
    /// its own keeps the region that its clipping path gives, and its members are looked at one by one.
    fn reshaped(n: &Node) -> bool {
        use vectorcraft_render::effects::{has_geometry, needs_reshaping};
        if n.clips() { has_geometry(&n.appearance.effects) } else { needs_reshaping(n) }
    }
    fn kept(
        n: &Arc<Node>,
        symbols: &SymbolBoxes,
        regions: &[craft_geom::Rect],
        renderer: &mut vectorcraft_render::Renderer,
        crop: ArtboardCrop,
        search: &mut Search,
    ) -> Option<Arc<Node>> {
        if matches!(crop, ArtboardCrop::Shown { .. }) && regions.is_empty() {
            return None;
        }
        // Preserve the members that feed a container's own paint or effects, even if a member
        // alone would miss the artboard. A layer without its own paint keeps its name when empty.
        // The leading members that `Node::editing_children` passes over (a Shaper group's source
        // art, an Image Trace object's hidden source image) always stay, so the members after them
        // keep their places.
        let plain_layer = matches!(n.kind, NodeKind::Layer { clip: false, .. });
        let plain_group = matches!(n.kind, NodeKind::Group { clip: false, .. });
        let clip = matches!(crop, ArtboardCrop::Shown { .. }).then(|| n.clipping_path_index()).flatten();
        if (plain_layer || plain_group || clip.is_some()) && has_plain_look(n) {
            if clip.is_some() && !reaches(n, symbols, regions, renderer, crop) {
                return None;
            }
            let skipped = if clip.is_some() { 0 } else { n.children().map_or(0, Vec::len).saturating_sub(n.editing_children().len()) };
            let mut container = Node::clone(n);
            let children = container.children_mut()?;
            // A clip group shows its members inside its clipping path only.
            let region = clip.and_then(|at| children.get(at)).map(|path| ClipRegion::new(path.clone()));
            let inside = region.as_ref().map(|clip| clipped_regions(&clip.path, symbols, regions));
            let clips = search.clips.len();
            // The paint of a clipping path can reach past it, as a brush stroke does, and is masked too.
            let painted = clip.and_then(|at| children.get_mut(at)).is_some_and(|path| {
                if path.visible && !reaches(path, symbols, regions, renderer, crop) {
                    // Zero opacity keeps the clipping geometry and excludes the path's paint.
                    Arc::make_mut(path).opacity = 0.0;
                }
                path.visible && (path.opacity > 0.0 || path.opacity.is_nan()) && vectorcraft_render::effects::clip_paints(path)
            });
            let member_regions = inside.as_deref().unwrap_or(regions);
            let masked = if painted { regions } else { member_regions };
            search.clips.extend(region);
            *children =
                children
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| {
                        if i < skipped || clip == Some(i) { Some(c.clone()) } else { kept(c, symbols, member_regions, renderer, crop, search) }
                    })
                    .collect();
            search.clips.truncate(clips);
            let shows = plain_layer || children.len() > skipped;
            return if shows { mask_kept(Arc::new(container), symbols, masked, renderer, crop, search) } else { None };
        }
        if !reaches(n, symbols, regions, renderer, crop) {
            return None;
        }
        // The regions are inside the bounds of the clipping paths, whose shapes can leave out more.
        if !search.clips.is_empty() && painted_box(n, symbols, renderer).is_some_and(|b| !search.shows(b, regions)) {
            return None;
        }
        let whole = !matches!(crop, ArtboardCrop::Shown { elsewhere: MembersElsewhere::FacesOut | MembersElsewhere::EffectsOff, .. });
        let shown = if whole { n.clone() } else { members_kept(n, &mut vec![], symbols, regions, renderer, crop, search) };
        mask_kept(shown, symbols, regions, renderer, crop, search)
    }
    /// A group or layer around the objects that [`members_kept`] looks at.
    struct Around {
        /// It without its members, its opacity mask and its clipping.
        empty: Node,
        /// How its effects move its members ([`members_map`]).
        map: craft_geom::Affine,
        clip: Option<ClipRegion>,
    }
    /// `n` without what `crop` takes from the members ([`MembersElsewhere`]) that its effects, and those of the groups
    /// and layers `around` it, draw outside `regions`. The members stay as they are when such an effect reads them
    /// together ([`members_map`]). The effects around a hidden member leave it in its place.
    fn members_kept(
        n: &Arc<Node>,
        around: &mut Vec<Around>,
        symbols: &SymbolBoxes,
        regions: &[craft_geom::Rect],
        renderer: &mut vectorcraft_render::Renderer,
        crop: ArtboardCrop,
        search: &Search,
    ) -> Arc<Node> {
        let Some(children) = n.children().filter(|_| n.visible) else { return n.clone() };
        let Some(map) = members_map(symbols.document(), n) else { return n.clone() };
        let effects_off = matches!(crop, ArtboardCrop::Shown { elsewhere: MembersElsewhere::EffectsOff, .. });
        let clip = n.clipping_path_index();
        let skipped = if clip.is_some() { 0 } else { children.len().saturating_sub(n.editing_children().len()) };
        let mut empty = Node::clone(n);
        empty.set_clips(false);
        empty.extras_mut().mask = None;
        if let Some(members) = empty.children_mut() {
            members.clear();
        }
        around.push(Around { empty, map, clip: clip.and_then(|at| children.get(at)).map(|path| ClipRegion::new(path.clone())) });
        let mut left = Vec::with_capacity(children.len());
        for (i, c) in children.iter().enumerate() {
            let counts = if effects_off { effects_to_turn_off(c, &search.off) } else { can_have_faces(c) };
            if i < skipped || clip == Some(i) || !counts {
                left.push(c.clone());
                continue;
            }
            let shows = if c.visible {
                reaches_around(c, around, symbols, regions, renderer, crop, search)
            } else {
                reaches(c, symbols, regions, renderer, crop)
            };
            if shows {
                left.push(members_kept(c, around, symbols, regions, renderer, crop, search));
            } else if effects_off {
                left.push(Arc::new(with_effects_off(c, &search.off)));
            }
        }
        around.pop();
        let mut out = Node::clone(n);
        if let Some(members) = out.children_mut() {
            *members = left;
        }
        Arc::new(out)
    }
    /// Can `n`, an object in it, or a symbol, a pattern or a brush that they draw with have a 3D effect in Rendered
    /// mode?
    fn can_have_faces(n: &Node) -> bool {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::swatches::{node_paints, walk_with_masks_once};

        let mut found = false;
        walk_with_masks_once(n, &mut HashSet::new(), &mut |n| {
            found = found
                || can_render(n)
                || matches!(n.kind, NodeKind::SymbolInstance { .. })
                || vectorcraft_brush::has_brush(n)
                || node_paints(n).any(|paint| matches!(paint, Paint::Pattern { .. }));
        });
        found
    }
    /// [`reaches`] of `n` where the groups and layers `around` it, the outermost first, draw it. Each one is
    /// measured with `n` alone in it. The place of its reference point is then another one than with all members,
    /// so what is measured lies beside its place by a move, which the maps of the two tell. A rectangle stands for
    /// what the clipping path of a group leaves of `n`, when only raster effects and Transform effects that change no
    /// length draw after the clipping.
    fn reaches_around(
        n: &Arc<Node>,
        around: &[Around],
        symbols: &SymbolBoxes,
        regions: &[craft_geom::Rect],
        renderer: &mut vectorcraft_render::Renderer,
        crop: ArtboardCrop,
        search: &Search,
    ) -> bool {
        use craft_geom::shapes;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Appearance;
        use vectorcraft_render::effects::is_geometry;

        let keeps_lengths = |map: craft_geom::Affine| {
            let [a, b, c, d, ..] = map.as_coeffs();
            (a.hypot(b) - 1.0).abs() < 1e-9 && (c.hypot(d) - 1.0).abs() < 1e-9 && (a * c + b * d).abs() < 1e-9
        };

        // The map takes `drawn` to its place.
        let (mut drawn, mut to_place) = (n.clone(), craft_geom::Affine::IDENTITY);
        for group in around.iter().rev() {
            let reshapes = group.empty.appearance.effects.iter().any(|e| e.visible && is_geometry(&e.id) && e.id != "distort.transform");
            let cuts_first = !reshapes && keeps_lengths(group.map);
            if let Some(clip) = group.clip.as_ref().filter(|_| cuts_first)
                && let Some(b) = painted_box(&drawn, symbols, renderer)
            {
                let left = clipped_regions(&clip.path, symbols, &[b + to_place.translation()]).first().copied();
                let Some(left) = left.filter(|b| clip.shows(*b, &search.work)) else { return false };
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                drawn = Arc::new(Node::path(n.id, shapes::rectangle(left), look));
                to_place = craft_geom::Affine::IDENTITY;
            }
            let mut alone = group.empty.clone();
            if let Some(members) = alone.children_mut() {
                members.push(drawn);
            }
            drawn = Arc::new(alone);
            let Some(map) = members_map(symbols.document(), &drawn) else { return true };
            to_place = group.map * to_place * map.inverse();
            let back = group.map.inverse();
            if !to_place.is_finite() || !back.is_finite() {
                return true;
            }
            // Offset Path also grows the clipping path, and a Transform effect can scale it and not the strokes of
            // the members, so the two are compared after such an effect.
            if let Some(clip) = group.clip.as_ref().filter(|_| !cuts_first) {
                // test-lint: allow brush-reach `live_brush_reach` adds the live effects in the brush art
                let room = vectorcraft_brush::reach_within(symbols, &drawn) + live_brush_reach(&drawn, symbols);
                let bounds = renderer.effect_bounds(symbols, &drawn).map(|b| b.inflate(room, room) + to_place.translation());
                let inside = |b| clipped_regions(&clip.path, symbols, &[back.transform_rect_bbox(b)]).first().copied();
                if bounds.is_some_and(|b| !inside(b).is_some_and(|b| clip.shows(b, &search.work))) {
                    return false;
                }
            }
        }
        let moved: Vec<_> = regions.iter().map(|r| *r - to_place.translation()).collect();
        if !reaches(&drawn, symbols, &moved, renderer, crop) {
            return false;
        }
        search.clips.is_empty() || painted_box(&drawn, symbols, renderer).is_none_or(|b| search.shows(b + to_place.translation(), regions))
    }
    /// Whether `n` is a layer without a look of its own that holds nothing but such layers.
    fn is_empty_layer(n: &Node) -> bool {
        let empty = || n.children().into_iter().flatten().all(|c| is_empty_layer(c));
        matches!(n.kind, NodeKind::Layer { clip: false, .. }) && has_plain_look(n) && empty()
    }
    /// `n`, which shows in `regions` only, with the art of its opacity mask there, for
    /// [`ArtboardCrop::Shown`]. `None` when its mask is drawn, has no art there and hides what is outside that art.
    /// The mask of an object whose effects move or reshape it, which move its mask too, stays whole.
    /// `search` keeps the cropped art of each mask, which the objects that share the mask share too. So the mask art is
    /// compared with the bounds of the clipping paths around the object and not with their shapes.
    fn mask_kept(
        mut n: Arc<Node>,
        symbols: &SymbolBoxes,
        regions: &[craft_geom::Rect],
        renderer: &mut vectorcraft_render::Renderer,
        crop: ArtboardCrop,
        search: &mut Search,
    ) -> Option<Arc<Node>> {
        if !matches!(crop, ArtboardCrop::Shown { .. }) || vectorcraft_render::effects::has_geometry(&n.appearance.effects) {
            return Some(n);
        }
        let Some(mask) = &n.extras().mask else { return Some(n) };
        let key: MaskRegions = (Arc::as_ptr(&mask.art), regions.iter().map(|r| [r.x0, r.y0, r.x1, r.y1].map(f64::to_bits)).collect());
        let left = if let Some((_, left)) = search.masks.get(&key) {
            left.clone()
        } else {
            let art = vectorcraft_doc::symbol_overrides::root_shown(&mask.art);
            let clips = std::mem::take(&mut search.clips);
            let left = kept(&art, symbols, regions, renderer, crop, search).filter(|art| !is_empty_layer(art));
            search.clips = clips;
            // The stored art keeps its address reserved for this cache entry.
            search.masks.insert(key, (mask.art.clone(), left.clone()));
            left
        };
        let hides = matches!(crop, ArtboardCrop::Shown { masked: true, .. }) && !mask.disabled && mask.clip != mask.invert;
        if left.is_none() && hides {
            return None;
        }
        let mut extras = Arc::make_mut(&mut n).extras_mut();
        match left {
            Some(art) => {
                if let Some(mask) = extras.mask.as_mut() {
                    mask.art = art;
                }
            }
            None => extras.mask = None,
        }
        drop(extras);
        Some(n)
    }
    let symbols = doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach);
    let mut d = doc.clone();
    let mut search = Search { off: EffectsOffSymbols::of(doc), ..Default::default() };
    d.layers = without_lobe_fallback(|| doc.layers.iter().filter_map(|l| kept(l, &symbols, regions, renderer, crop, &mut search)).collect());
    d
}

/// A Transform effect moves the mask of its object along, so the mask art of an object that it brings
/// onto the artboard counts although it lies beside the artboard itself. The mask of a clip group shows
/// past the clipping path when the path paints on the artboard, and only inside it otherwise. An object
/// that its effects leave nothing of shows no mask.
#[test]
fn shown_art_keeps_the_mask_art_of_moved_objects_and_of_painted_clipping_paths() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, OpacityMask};

    let board = Rect::new(0.0, 0.0, 100.0, 100.0);
    let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square =
        |doc: &mut Document, x: f64, look: Appearance| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 90.0)), look);
    // Whether the art counts of a mask at 60 pt, on the artboard, or at 205 pt, beside it.
    let mask_counts = |mut doc: Document, mut masked: Node, x: f64| {
        let art = square(&mut doc, x, black());
        let id = art.id;
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        doc.insert(doc.default_layer(), 0, masked).unwrap();
        ids_with_masks(&shown_art(&doc, &[board], HiddenArtwork::Omitted)).contains(&id)
    };

    let mut doc = Document::new(100.0, 100.0);
    let mut moved = square(&mut doc, 200.0, black());
    moved.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": -180}), visible: true }];
    assert!(mask_counts(doc, moved, 205.0), "the mask of an object that an effect moves onto the artboard");

    let emptied = || Effect { id: "path.offsetPath".into(), params: json!({"offset": -60}), visible: true };
    let mut doc = Document::new(100.0, 100.0);
    let mut nothing = square(&mut doc, 10.0, black());
    nothing.appearance.effects = vec![emptied()];
    assert!(!mask_counts(doc, nothing, 60.0), "the mask of an object that an effect leaves nothing of");

    let moved_away = Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true };
    for (paint, visible, effect, counts) in [
        (Paint::solid(Color::BLACK), true, None, true),
        (Paint::None, true, None, false),
        (Paint::solid(Color::BLACK), false, None, false),
        (Paint::solid(Color::BLACK), true, Some(moved_away), false),
        (Paint::solid(Color::BLACK), true, Some(emptied()), false),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        let what = format!("a clipping path with {paint:?}, visible {visible}, with {effect:?}");
        let mut clip = square(&mut doc, 10.0, Appearance::basic(paint, Paint::None, 0.0));
        clip.visible = visible;
        clip.appearance.effects.extend(effect);
        let member = square(&mut doc, 12.0, black());
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        assert_eq!(mask_counts(doc, group, 60.0), counts, "{what}");
    }

    let mut doc = Document::new(100.0, 100.0);
    let shape = square(&mut doc, 10.0, black());
    let clip = Node::group(doc.alloc_id(), vec![Arc::new(shape)]);
    let member = square(&mut doc, 12.0, black());
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    assert!(!mask_counts(doc, group, 60.0), "a group clips without painting");
}

/// The symbols made of changed instances hold a limited number of objects together. An instance past the
/// limit keeps the document's symbol.
#[test]
fn a_changed_instance_past_the_object_limit_keeps_its_symbol() {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_doc::{Appearance, SymbolOverride};

    let mut doc = Document::new(100.0, 100.0);
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    doc.symbols.push(Symbol { name: "Leaf".into(), art: Arc::new(art), dynamic: true });
    let mut instances: Vec<Arc<Node>> = (0..2)
        .map(|_| {
            let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: Affine::IDENTITY });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { opacity: Some(0.5), ..Default::default() }];
            Arc::new(n)
        })
        .collect();
    let mut overridden = OverriddenArt::new(&doc);
    // Each symbol made takes one object of room and one more for each object in it.
    overridden.room = 3;
    overridden.all_apart(&mut instances, false);
    let keeps_symbol = |n: &Arc<Node>| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Leaf");
    assert_eq!(instances.iter().map(keeps_symbol).collect::<Vec<_>>(), [false, true]);
    assert_eq!(overridden.take_made().len(), 1);
}

/// The walks over the art that a file draws look at an opacity mask once, also when two objects share each mask and
/// the masks are in each other. A changed instance in the innermost mask makes one symbol, and the objects go on
/// sharing their masks.
#[test]
fn walks_over_drawn_art_look_at_a_shared_mask_once() {
    use vectorcraft_doc::{OpacityMask, SymbolOverride};

    let levels = 24;
    let mut doc = Document::new(100.0, 100.0);
    let leaf = Node::group(doc.alloc_id(), vec![]);
    doc.symbols.push(Symbol { name: "Leaf".into(), art: Arc::new(leaf), dynamic: true });
    let mut art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: Default::default() });
    art.extras_mut().symbol_overrides = vec![SymbolOverride { opacity: Some(0.5), ..Default::default() }];
    for _ in 0..levels {
        let mask = OpacityMask::new(art, true);
        let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
        let pair = vec![masked(), masked()];
        art = Node::group(doc.alloc_id(), pair);
    }

    let mut visited = vec![];
    walk_drawn(&art, (false, Around::default()), &mut HashSet::new(), &mut |n, _| visited.push(n.id));
    // Each level has a group and its two members, and the innermost mask has the instance.
    assert_eq!(visited.len(), 3 * levels + 1);
    assert_eq!(visited.iter().collect::<HashSet<_>>().len(), visited.len());

    let mut overridden = OverriddenArt::new(&doc);
    let mut parts = vec![Arc::new(art)];
    overridden.all_apart(&mut parts, false);
    assert_eq!(overridden.take_made().len(), 1);
    let mut at = parts[0].clone();
    for level in 0..levels {
        let masks = at.children().unwrap().iter().map(|c| c.extras().mask.as_ref().unwrap().art.clone());
        let [first, second] = <[Arc<Node>; 2]>::try_from(masks.collect::<Vec<_>>()).unwrap();
        assert!(Arc::ptr_eq(&first, &second), "the members at level {level} share their mask");
        at = first;
    }
    assert!(matches!(&at.kind, NodeKind::SymbolInstance { symbol, .. } if symbol != "Leaf"), "{:?}", at.kind);
}

/// A mask that two objects share is looked at twice when only one of them is in a group with an effect that reshapes its
/// members, and no more often than that when the masks are in each other.
#[test]
fn a_walk_over_drawn_art_looks_at_a_shared_mask_again_where_it_is_resized() {
    use vectorcraft_doc::OpacityMask;

    let levels = 24;
    let mut doc = Document::new(100.0, 100.0);
    let mut art = Node::group(doc.alloc_id(), vec![]);
    let leaf = art.id;
    for _ in 0..levels {
        let mask = OpacityMask::new(art, true);
        let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
        let (apart, member) = (masked(), masked());
        let mut reshaping = Node::group(doc.alloc_id(), vec![member]);
        reshaping.appearance.effects = vec![vectorcraft_render::effects::new_effect("distort.transform", &json!({"scaleH": 110})).unwrap()];
        art = Node::group(doc.alloc_id(), vec![apart, Arc::new(reshaping)]);
    }

    let mut visited = vec![];
    walk_drawn(&art, (false, Around::default()), &mut SeenMasks::new(), &mut |n, around| visited.push((n.id, around.resized)));
    let at_leaf: Vec<bool> = visited.iter().filter(|(id, _)| *id == leaf).map(|(_, resized)| *resized).collect();
    assert_eq!(at_leaf, [false, true]);
    // The four objects of the top level once, those of each other level and the leaf twice.
    assert_eq!(visited.len(), 4 + 2 * (4 * (levels - 1) + 1));
}

/// `doc` with the background colors of `artboards` drawn behind its art
/// ([`Document::with_artboard_fills`]), what exports and print draw, unless `p` turns
/// `includeArtboardFill` off (Export for Screens › Include Artboard Fill; on by default).
pub(crate) fn with_artboard_fills<'a>(
    doc: &'a Document,
    p: &Value,
    artboards: impl IntoIterator<Item = usize>,
) -> std::result::Result<Cow<'a, Document>, String> {
    let include = include_artboard_fill(p)?;
    Ok(include.then(|| doc.with_artboard_fills(artboards)).flatten().map_or(Cow::Borrowed(doc), Cow::Owned))
}

pub(crate) fn include_artboard_fill(p: &Value) -> std::result::Result<bool, String> {
    match p.get("includeArtboardFill") {
        None | Some(Value::Null) => Ok(true),
        Some(v) => v.as_bool().ok_or_else(|| "`includeArtboardFill` must be true or false".into()),
    }
}

/// `p` without its artboard choice, also inside its SVG options (for documents made of one
/// synthetic artboard, and for callers that pick the artboard themselves).
pub(super) fn without_artboards(p: &Value) -> Value {
    let strip = |o: &mut serde_json::Map<String, Value>| ARTBOARD_PARAMS.iter().for_each(|k| _ = o.remove(*k));
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        strip(o);
        if let Some(svg) = o.get_mut("svg").and_then(Value::as_object_mut) {
            strip(svg);
        }
    }
    q
}

/// `p` for encoding a selection, which has one artboard of its own ([`selection_doc`]) and is written
/// on it, whatever artboards or bounds of the art `p` asks for. A PDF or `.ai` file with
/// `useArtboards: false` still carries no editing data. An EPS is written on its artboard
/// only when asked to. A `useArtboards` that is not true or false is an error of command `cmd`.
pub fn selection_page_params(cmd: &str, f: &Format, p: &Value) -> Result<Value> {
    if let Some(svg) = p.get("svg") {
        super::encode::use_artboards(cmd, svg)?;
    }
    // A legacy `.ai` file has no editing data to leave out.
    let art_page = super::encode::use_artboards(cmd, p)? == Some(false) && matches!(f.id, "pdf" | "ai") && !super::save::legacy_file(cmd, f, p);
    let mut q = without_artboards(p);
    if let Some(o) = q.as_object_mut() {
        if art_page {
            o.insert(super::encode::ART_PAGE_IS_ARTBOARD.into(), json!(true));
        } else {
            o.remove("useArtboards");
        }
        if let Some(svg) = o.get_mut("svg").and_then(Value::as_object_mut) {
            svg.remove("useArtboards");
        }
        if f.id == "eps" {
            o.insert("useArtboards".into(), json!(true));
        }
    }
    Ok(q)
}

/// Expands the saved presets the export format reads into encoder options.
pub fn expand_export_presets<'a>(s: &Session, cmd: &str, f: &Format, p: &'a Value) -> Result<Cow<'a, Value>> {
    let legacy = super::save::legacy_file(cmd, f, p);
    if export_reads(f, legacy, "preset") {
        super::pdf::expand_preset(s, cmd, p)
    } else if export_reads(f, legacy, "flattenerPreset") {
        super::eps::with_flattener(s, cmd, Cow::Borrowed(p))
    } else {
        Ok(Cow::Borrowed(p))
    }
}

/// Prepares the export document and its PDF title setting.
fn source<'a>(s: &'a Session, f: &Format, p: &Value, cmd: &str) -> Result<(Cow<'a, Document>, bool)> {
    let st = s.doc()?;
    let doc = export_doc(st, f, p, cmd)?;
    // The objects written (all, or with selectedOnly the selected ones) are checked.
    check_images_in(cmd, f.id, &doc, crate::cmd::links::LinkBase::of(st), p)?;
    let display_doc_title = super::has_own_title(&doc);
    Ok((super::titled_for_export(&doc, st.path.as_deref(), f.id).map_or(doc, Cow::Owned), display_doc_title))
}

/// Returns the selected artwork in its original layers and groups (see [`isolated`]) with one
/// artboard sized to its crop, only the resources the objects use, and the slices that meet the crop.
/// Objects on template layers are left out. For `txt`, the selected objects share one layer and
/// enclosing clipping paths are left out. Type hidden by its clips is measured and exported without
/// them. HP-GL and formats that apply no clips use their own crops ([`CropKind`]). The error for
/// a selection with no exportable artwork names `cmd`.
pub fn selection_doc(st: &DocState, cmd: &str, format: &str) -> Result<(Document, craft_geom::Rect)> {
    let ids = artwork_of(st);
    let doc = &st.doc;
    let kind = CropKind::of(format);
    let isolated = match kind {
        CropKind::Art => isolated(doc, &ids, "Selection", LinkBase::of(st)),
        CropKind::Plot | CropKind::Drawing | CropKind::Whole => OutputCrops::of(doc, &ids, LinkBase::of(st)).isolated_as(&ids, "Selection", kind),
    };
    let (mut d, bounds) = isolated
        .or_else(|| {
            let bounds = (format == "txt").then(|| type_bounds(doc, &ids)).flatten()?;
            Some((cut_out(doc, &ids, bounds, "Selection"), bounds))
        })
        .ok_or_else(|| bad(cmd, "select something to export"))?;
    if format == "txt" {
        let mut layer = Node::layer(d.alloc_id(), "Selection", vectorcraft_doc::LayerColor::Preset(0));
        if let Some(ch) = layer.children_mut() {
            *ch = ids.iter().filter_map(|id| doc.node(*id).cloned().map(Arc::new)).collect();
        }
        d.layers = vec![Arc::new(layer)];
    }
    Ok((d, bounds))
}

/// The bounds of the objects `ids` that are or hold type, without the clips around them; `None` when
/// none does.
fn type_bounds(doc: &Document, ids: &[NodeId]) -> Option<craft_geom::Rect> {
    let holds_type = |n: &&Node| {
        let mut found = false;
        n.walk(&mut |c| found |= matches!(c.kind, NodeKind::Text(_)));
        found
    };
    let symbols = doc.symbol_boxes();
    let typed = ids.iter().filter_map(|id| doc.node(*id)).filter(holds_type);
    typed.filter_map(|n| vectorcraft_render::effect_bounds(&symbols, n)).reduce(|a, b| a.union(b))
}

/// The selected objects (their top-most selected ancestors) that are artwork: those on template
/// layers are guides and are left out. With an object of a dynamic symbol instance's art selected,
/// the instance is exported whole.
pub(crate) fn selected_artwork(s: &Session) -> Result<Vec<NodeId>> {
    Ok(artwork_of(s.doc()?))
}

/// [`selected_artwork`] of document `st`.
fn artwork_of(st: &DocState) -> Vec<NodeId> {
    let ids = edit::roots_in_paint_order(&st.doc, &st.selection.objects);
    let is_template = |id| st.doc.node(id).is_some_and(|l| matches!(l.kind, NodeKind::Layer { template: true, .. }));
    // On a template layer or sublayer, at any depth.
    let on_template = |id| st.doc.ancestry(id).is_some_and(|a| a.into_iter().any(is_template));
    ids.into_iter().filter(|id| !on_template(*id)).collect()
}

/// The crop of an export of objects `ids` of `doc` alone ([`isolated`]): the bounds the renderer
/// measures for what it draws for them, their effects and brush art included
/// ([`vectorcraft_render::output_bounds`]; symbol instances are measured by their art, and type by its
/// letters and their strokes), with what the layers and groups that hold them apply (an object of a
/// clip group or clipping layer counts by the part of its bounds that the clip shows, [`crop_of`]) and
/// without the template sublayers in them ([`Document::without_template_sublayers`]), `None` when they
/// have none or the clips hide them all. Objects that are only blank type have the crop of their layout
/// boxes. An instance of a symbol whose only art is in template layers has none in any format: like an
/// object on a template layer ([`selected_artwork`]), it is a guide, also for a legacy version 7 `.ai`
/// file. A clipping path in `ids` has the box of the region it clips to. A placed file counts as far as
/// it is read: [`OutputCrops`] reads it first.
pub(crate) fn export_crop(doc: &Document, ids: &[NodeId]) -> Option<craft_geom::Rect> {
    crop_by(doc, ids, CropKind::Art)
}

/// The crop of `kind` of objects `ids` ([`export_crop`]), or the crop by layout boxes when that is
/// `None`, as for blank type. A template layer that holds one of `ids` shows it, so the crop empties
/// template sublayers once the objects are in their layers. An instance whose art an appearance reads is
/// measured by the copy of its symbol that the file draws ([`Document::with_read_symbols_apart`]). The
/// file holds only the objects [`alone`], so the objects that are left out decide nothing about the
/// symbols that the exported ones show. When the copies that their clipping paths make do not fit in the
/// limit on generated objects, those paths are open ([`opened_crop`]).
pub(super) fn crop_by(doc: &Document, ids: &[NodeId], kind: CropKind) -> Option<craft_geom::Rect> {
    let keep: HashSet<NodeId> = ids.iter().copied().collect();
    let alone = alone(doc, ids);
    let apart = alone.with_read_symbols_apart();
    let drawn = layers_with_art(&apart, &keep);
    let filtered = apart.without_template_sublayers();
    // The file draws brush art without the fills that Don't Fill Open Paths leaves out.
    let filtered = filtered.with_open_fills_hidden();
    let opened = opened_crop(&filtered, &drawn, &keep);
    let (measured, drawn) = opened.as_ref().map_or((&*filtered, &drawn), |d| (d, &d.layers));
    let symbols = measured.symbol_boxes();
    let bounds = drawn.iter().filter_map(|l| kind.bounds(&symbols, l, &keep)).reduce(|a, b| a.union(b));
    let layout = || drawn.iter().filter_map(|l| kind.layout(&symbols, l, &keep)).reduce(|a, b| a.union(b));
    bounds.or_else(layout)
}

/// `doc` with `layers`, which hold the exported objects `keep`, to measure their crop in when the copies in
/// the clipping paths do not fit ([`vectorcraft_render::encode::opened_for_size`]). A clipping path in
/// `keep`, or with one of those objects in it, contributes to the crop. `None` when the copies fit.
fn opened_crop(doc: &Document, layers: &[Arc<Node>], keep: &HashSet<NodeId>) -> Option<Document> {
    let picked = |clip: &Node| {
        let mut found = false;
        clip.walk(&mut |n| found |= keep.contains(&n.id));
        found
    };
    vectorcraft_render::encode::opened_for_size(doc, layers, &picked)
}

/// The layers of `apart`, the objects `keep` [`alone`] with the symbols that appearances read apart
/// ([`Document::with_read_symbols_apart`]), without the template sublayers and the objects that hold no
/// art ([`Document::empty_artless_objects`]).
fn layers_with_art(apart: &Document, keep: &HashSet<NodeId>) -> Vec<Arc<Node>> {
    let mut drawn = apart.layers.clone();
    Document::empty_template_sublayers(&mut drawn);
    let held = drawn.clone();
    apart.without_template_layers().empty_artless_objects(&mut drawn);
    for (l, held) in drawn.iter_mut().zip(&held) {
        restore_picked_clips(l, held, keep);
    }
    drawn
}

/// Puts back into `n`, which is `held` with its artless objects emptied, the clipping groups and layers
/// whose clipping path, or an object in it, is in `keep`: a clipping path picked itself is measured by
/// the region it clips to, also when nothing in that region is exported with it.
fn restore_picked_clips(n: &mut Arc<Node>, held: &Arc<Node>, keep: &HashSet<NodeId>) {
    if Arc::ptr_eq(n, held) {
        return;
    }
    let count = |n: &Node| n.children().map_or(0, Vec::len);
    if count(n) == count(held) {
        let children = Arc::make_mut(n).children_mut().into_iter().flatten();
        for (c, held) in children.zip(held.children().into_iter().flatten()) {
            restore_picked_clips(c, held, keep);
        }
        return;
    }
    let mut picked = false;
    held.walk(&mut |h| {
        if let Some(clip) = h.clipping_path() {
            clip.walk(&mut |c| picked |= keep.contains(&c.id));
        }
    });
    if picked {
        n.clone_from(held);
    }
}

/// `doc` with only objects `ids`, each in the layers and groups that hold it ([`enclosed`], made
/// visible), to measure them. Hidden and template layers in `ids` are editing data and are left out.
/// A template layer that holds one of the other objects shows it. It has all resources of `doc`:
/// a file of the objects is a [`cut_out`].
pub(super) fn alone(doc: &Document, ids: &[NodeId]) -> Document {
    let mut d = doc.clone();
    let keep = ids.iter().copied().filter(|id| !doc.node(*id).is_some_and(|n| n.is_layer() && (!n.visible || n.is_template()))).collect();
    d.layers = enclosed(doc, &keep, true);
    d
}

/// The document written for objects `ids` of `doc`, which are on the layers they have [`alone`]: one
/// artboard `bounds` named `name`, with only the resources those objects use ([`cut_to_layers`]) and
/// the slices over the artboard.
fn cut_out(doc: &Document, ids: &[NodeId], bounds: craft_geom::Rect, name: &str) -> Document {
    let layers = enclosed(doc, &ids.iter().copied().collect(), true);
    let mut d = with_single_artboard(cut_to_layers(doc, layers), bounds, name);
    d.slices.retain(|slice| slice.rect.overlaps(bounds));
    d
}

/// `doc` with only what the crops of any of `ids` hold, to look for the placed files they show: the
/// layers and groups that hold one of `ids` are visible in the others too, and those that clip keep
/// their whole clipping path.
fn all_crops(doc: &Document, ids: &[NodeId]) -> Document {
    let mut keep: HashSet<NodeId> = ids.iter().copied().collect();
    let holders: HashSet<NodeId> = ids.iter().filter_map(|id| doc.ancestry(*id)).flat_map(|path| path.into_iter().rev().skip(1)).collect();
    keep.extend(holders.iter().filter_map(|id| source_member(doc.node(*id)?)).map(|source| source.id));
    let mut d = doc.clone();
    d.layers = enclosed(doc, &keep, true);
    d.edit_nodes_where(|n| holders.contains(&n.id), show_holder);
    d
}

/// What the crop of exported objects holds, by what the file draws of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CropKind {
    /// All they draw, brush art included, inside the clips around them.
    Art,
    /// The same without brush art: HP-GL draws a brushed stroke along its path, in live objects and
    /// symbols too.
    Plot,
    /// The whole objects, as DXF and DWG apply no clips. The brush art of the strokes in live objects
    /// counts, and other brushed strokes count by their width.
    Drawing,
    /// The whole objects with all brush art: WMF, PICT and CMX apply no clips either.
    Whole,
}

impl CropKind {
    /// The crop of a `format` file.
    pub(super) fn of(format: &str) -> Self {
        match format {
            "hpgl" => Self::Plot,
            "dxf" | "dwg" => Self::Drawing,
            "wmf" | "pict" | "cmx" => Self::Whole,
            _ => Self::Art,
        }
    }

    /// The crop of layer or object `n`, which holds the exported objects `keep`.
    fn bounds(self, symbols: &SymbolBoxes, n: &Node, keep: &HashSet<NodeId>) -> Option<craft_geom::Rect> {
        match self {
            Self::Art => vectorcraft_render::output_bounds_each(symbols, |measure| crop_of(n, keep, measure)),
            Self::Plot => vectorcraft_render::export_bounds_without_brush_art_each(symbols, |measure| crop_of(n, keep, measure)),
            Self::Drawing => vectorcraft_render::export_bounds_each(symbols, |measure| unclipped_crop_of(n, keep, measure)),
            Self::Whole => vectorcraft_render::output_bounds_each(symbols, |measure| unclipped_crop_of(n, keep, measure)),
        }
    }

    /// [`Self::bounds`] of the objects that draw nothing, as blank type does, by their layout boxes.
    fn layout(self, symbols: &SymbolBoxes, n: &Node, keep: &HashSet<NodeId>) -> Option<craft_geom::Rect> {
        let blank = |n: &Node| {
            if vectorcraft_render::export_bounds(symbols, n).is_some() {
                return None;
            }
            vectorcraft_render::effect_bounds(symbols, n)
        };
        match self {
            Self::Art | Self::Plot => crop_of(n, keep, &blank),
            Self::Drawing | Self::Whole => unclipped_crop_of(n, keep, &blank),
        }
    }
}

/// The [`export_crop`]s of many single objects of one document. The members of each layer or group
/// that holds them are read once, not once per object.
pub(crate) struct ObjectCrops<'a> {
    doc: &'a Document,
    /// The boxes of the document as it is drawn, without its template sublayers.
    symbols: SymbolBoxes<'a>,
    /// The layers, groups and compound paths met, without the members a crop leaves out ([`holder_part`]).
    holders: RefCell<HashMap<NodeId, Node>>,
    /// Whether the copies that all the clipping paths of the document make pass the limit. When they do
    /// not, those of one object do not either.
    copies_pass: OnceCell<bool>,
}

impl<'a> ObjectCrops<'a> {
    /// `doc` is the document with the symbols that appearances read apart
    /// ([`Document::with_read_symbols_apart`]), and `drawn` is `doc` without its template sublayers
    /// ([`Document::without_template_sublayers`]) and with the open fills hidden that it does not
    /// draw ([`Document::with_open_fills_hidden`]).
    pub(crate) fn new(doc: &'a Document, drawn: &'a Document) -> Self {
        Self { doc, symbols: drawn.symbol_boxes(), holders: RefCell::new(HashMap::new()), copies_pass: OnceCell::new() }
    }

    /// The [`export_crop`] of object `id` alone, and with `art` the same bounds without brush art,
    /// else the crop again.
    pub(crate) fn get(&self, id: NodeId, art: bool) -> Option<(craft_geom::Rect, craft_geom::Rect)> {
        let doc = self.doc;
        let mut part = Arc::new(doc.node(id)?.clone());
        let mut holders = self.holders.borrow_mut();
        for holder in doc.ancestry(id)?.into_iter().rev().skip(1) {
            let n = doc.node(holder)?;
            if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. }) {
                let cached = holders.entry(holder).or_insert_with(|| holder_part(n, vec![], true));
                part = Arc::new(holder_part(cached, vec![part], true));
            }
        }
        Document::empty_template_sublayers(std::slice::from_mut(&mut part));
        // Each crop has its own measurement limits, as in `isolated`.
        let keep = HashSet::from([id]);
        let opened = self.opened(&part, &keep);
        let boxes = opened.as_ref().map(Document::symbol_boxes);
        let symbols = boxes.as_ref().unwrap_or(&self.symbols);
        let part = opened.as_ref().and_then(|d| d.layers.first()).unwrap_or(&part);
        let crop = CropKind::Art.bounds(&symbols.unmeasured(), part, &keep).or_else(|| CropKind::Art.layout(&symbols.unmeasured(), part, &keep))?;
        let without_brush_art = |n: &Node| vectorcraft_render::effect_bounds_without_brush_art(symbols, n);
        let plain = if art { crop_of(part, &keep, &without_brush_art) } else { None };
        Some((crop, plain.unwrap_or(crop)))
    }

    /// The document to measure `part` in, the layer around the exported object `keep`, when the copies in
    /// its clipping paths do not fit ([`opened_crop`]).
    fn opened(&self, part: &Arc<Node>, keep: &HashSet<NodeId>) -> Option<Document> {
        let doc = self.symbols.document();
        let pass = || vectorcraft_render::effects::clip_copies_pass_limit(doc, &self.doc.layers);
        if !*self.copies_pass.get_or_init(pass) {
            return None;
        }
        opened_crop(doc, std::slice::from_ref(part), keep)
    }
}

/// The crops of exports of objects of one document, measured as output draws them: with the placed
/// files back ([`with_placed_files`]), once for every object measured, and read.
pub(crate) struct OutputCrops {
    doc: Document,
    /// Where the files are looked for from.
    base: LinkPaths,
    /// `doc` with those placed files of the objects measured back that they all link to in one way.
    shared: Document,
    /// `shared` with the files in `links` back too.
    full: Document,
    /// The links to the files that the objects measured link to in more than one way. For the crops
    /// that [`Self::own`] makes, the links that their objects have to those files.
    links: PlacedLinks,
    /// The crops made for objects with other links ([`Self::own`]), by those links.
    apart: RefCell<BTreeMap<PlacedLinks, Rc<OutputCrops>>>,
    /// Do the layers and groups met show a file with more than one link by themselves, without the
    /// objects they hold ([`Self::shows_relinked`])?
    holders: RefCell<HashMap<NodeId, bool>>,
    /// Do the symbols, patterns and graph designs of `doc` link to the files they show in all the
    /// ways of `links`? They count in the crop of every object.
    resources_agree: OnceCell<bool>,
}

impl OutputCrops {
    /// For the crops of objects `ids` of `doc`, each alone or some together: the files that just
    /// other objects show are not opened ([`all_crops`]). The files are looked for from `base`.
    pub(crate) fn of(doc: &Document, ids: &[NodeId], base: LinkBase<'_>) -> Self {
        let part = all_crops(doc, ids);
        let (relinked, once): (PlacedLinks, PlacedLinks) = placed_links(&part).into_iter().partition(|(_, links)| links.len() > 1);
        let shared = with_placed_files(doc, &part, &once, base).into_owned();
        Self::over(doc.clone(), shared, &part, relinked, LinkPaths::in_base(base))
    }

    /// The crops of the objects in `part` of `doc`, with the files in `links` put back in `shared`.
    fn over(doc: Document, shared: Document, part: &Document, links: PlacedLinks, base: LinkPaths) -> Self {
        let full = with_placed_files(&shared, part, &links, base.base()).into_owned();
        Self { doc, base, shared, full, links, apart: Default::default(), holders: Default::default(), resources_agree: OnceCell::new() }
    }

    /// Does `n`, with everything in it and the art of its brushes, show a placed file that the
    /// objects measured here link to in more than one way?
    fn shows_relinked(&self, n: &Node) -> bool {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |c| {
            found |= matches!(&c.kind, NodeKind::PlacedDocument(p) if self.links.contains_key(&p.key));
        });
        found || vectorcraft_brush::brush_dependencies(&self.doc, &[n]).iter().any(|p| self.links.contains_key(&p.key))
    }

    /// Can object `id` link to the files in `links` in other ways than those? Only when it, or what
    /// the layers and groups that hold it apply to it, shows such a file. The other objects in those
    /// are not looked at.
    fn may_differ(&self, id: NodeId) -> bool {
        let Some(path) = self.doc.ancestry(id) else { return false };
        self.doc.node(id).is_some_and(|n| self.shows_relinked(n))
            || path
                .iter()
                .rev()
                .skip(1)
                .filter_map(|holder| self.doc.node(*holder))
                .any(|n| *self.holders.borrow_mut().entry(n.id).or_insert_with(|| self.shows_relinked(&holder_part(n, vec![], false))))
    }

    /// The crops of objects `ids` alone, when other objects measured here link to a file they show in
    /// another way: a file found just through such a link is not theirs, as when they are exported
    /// alone. `None` when the links are the same. Objects with the same links share one read of
    /// those files, and the files linked in one way are not read again.
    pub(crate) fn own(&self, ids: &[NodeId]) -> Option<Rc<Self>> {
        if self.links.values().all(|links| links.len() < 2) {
            return None;
        }
        let links_in = |part: &Document| {
            let mut links = placed_links(part);
            links.retain(|key, _| self.links.contains_key(key));
            links
        };
        let agree = |links: &PlacedLinks| links.iter().all(|(key, links)| self.links.get(key) == Some(links));
        let resources_agree = || *self.resources_agree.get_or_init(|| agree(&links_in(&all_crops(&self.doc, &[]))));
        if !ids.iter().any(|id| self.may_differ(*id)) && resources_agree() {
            return None;
        }
        let part = all_crops(&self.doc, ids);
        let links = links_in(&part);
        if agree(&links) {
            return None;
        }
        let mut apart = self.apart.borrow_mut();
        let over = |links| Self::over(self.doc.clone(), self.shared.clone(), &part, links, self.base.clone());
        let own = apart.entry(links.clone()).or_insert_with(|| Rc::new(over(links)));
        Some(own.clone())
    }

    /// What `measure` finds of the document with its files back, those that the crops of any of `ids`
    /// show ([`all_crops`]) read.
    pub(crate) fn measure<T>(&self, ids: &[NodeId], measure: impl FnOnce(&Document) -> T) -> T {
        self.measure_reading(all_crops(&self.full, ids), measure)
    }

    /// What `measure` finds of the document with its files back, those that `part` of it shows read
    /// ([`vectorcraft_render::placed_document::read_drawn_files`]).
    fn measure_reading<T>(&self, part: Document, measure: impl FnOnce(&Document) -> T) -> T {
        let _reads = self.full.use_prepared_placed_reads();
        let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
        vectorcraft_render::placed_document::read_drawn_files(&part);
        drop(part);
        measure(&self.full)
    }

    /// The [`export_crop`] of objects `ids`, with the files found through their own links
    /// ([`Self::own`]).
    pub(crate) fn crop(&self, ids: &[NodeId]) -> Option<craft_geom::Rect> {
        self.crop_as(ids, CropKind::Art)
    }

    /// [`Self::crop`] of `kind`.
    fn crop_as(&self, ids: &[NodeId], kind: CropKind) -> Option<craft_geom::Rect> {
        if let Some(own) = self.own(ids) {
            return own.crop_as(ids, kind);
        }
        self.measure_reading(alone(&self.full, ids), |full| crop_by(full, ids, kind))
    }

    /// Those of objects `ids` that have a box without the clips around them. One that holds no art, such
    /// as an instance of a symbol with only template art, has none. Art that paints nothing has one, and
    /// so has art that its clips hide.
    pub(crate) fn with_boxes(&self, ids: &[NodeId]) -> HashSet<NodeId> {
        let mut found = HashSet::new();
        if ids.is_empty() {
            return found;
        }
        let keep: HashSet<NodeId> = ids.iter().copied().collect();
        let alone = alone(&self.full, ids);
        let apart = alone.with_read_symbols_apart();
        let filtered = apart.without_template_sublayers();
        let symbols = filtered.symbol_boxes();
        for l in layers_with_art(&apart, &keep) {
            l.walk(&mut |n| {
                if keep.contains(&n.id) && n.geometric_bounds_with(&symbols).is_some() {
                    found.insert(n.id);
                }
            });
        }
        found
    }

    /// Objects `ids` [`alone`] with the resources they use, on one artboard named `name`: their [`Self::crop`] (`None` when
    /// they have none). The template sublayers that the crop leaves out keep their art here, for the
    /// editing data of the file: the writers leave them out of what they draw, except the legacy
    /// `.ai` one ([`for_format`]).
    pub(crate) fn isolated(&self, ids: &[NodeId], name: &str) -> Option<(Document, craft_geom::Rect)> {
        self.isolated_as(ids, name, CropKind::Art)
    }

    /// [`Self::isolated`] with the crop of `kind`.
    pub(super) fn isolated_as(&self, ids: &[NodeId], name: &str, kind: CropKind) -> Option<(Document, craft_geom::Rect)> {
        self.isolated_on(ids, name, kind, |_| None)
    }

    /// [`Self::isolated_as`], on the artboard that `page` gives for the crop instead of the crop itself
    /// when it gives one.
    pub(super) fn isolated_on(
        &self,
        ids: &[NodeId],
        name: &str,
        kind: CropKind,
        page: impl FnOnce(craft_geom::Rect) -> Option<craft_geom::Rect>,
    ) -> Option<(Document, craft_geom::Rect)> {
        let crop = self.crop_as(ids, kind)?;
        let bounds = page(crop).unwrap_or(crop);
        Some((cut_out(&self.doc, ids, bounds, name), bounds))
    }
}

/// [`OutputCrops::isolated`] of objects `ids` of `doc`, whose links are looked for from `base`, for one
/// export.
pub(crate) fn isolated(doc: &Document, ids: &[NodeId], name: &str, base: LinkBase<'_>) -> Option<(Document, craft_geom::Rect)> {
    OutputCrops::of(doc, ids, base).isolated(ids, name)
}

/// `doc`, objects alone ([`isolated`]), with its template layers emptied ([`Document::without_template_layers_for_output`]), when
/// the file that command `cmd` writes in format `f` with options `p` is a legacy version 7 `.ai`
/// file: it draws the art of template layers and has no editing data. `None` when `doc` is written as
/// it is.
pub fn for_format(cmd: &str, f: &Format, p: &Value, doc: &Document) -> Option<Document> {
    if !super::save::legacy_file(cmd, f, p) {
        return None;
    }
    match doc.without_template_layers_for_output() {
        Cow::Owned(d) => Some(d),
        Cow::Borrowed(_) => None,
    }
}

/// File → Export Selection: the selected objects alone, cropped to the bounds the renderer
/// measures for what they draw, their effects included ([`isolated`]), whatever artboards or
/// bounds of the art the options ask for ([`selection_page_params`]). Objects on template layers
/// are guides, not artwork, and are left out.
pub(super) fn export_selection(s: &mut Session, p: &Value) -> Result<Value> {
    super::over_own_file_at(s, p, |s| write_selection(s, p))
}

/// [`export_selection`] while the document's own file is compared before it is replaced.
fn write_selection(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = EXPORT_SELECTION;
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let path = text_param(p, "path", C)?;
    if let Some(path) = path {
        super::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let lossy = if path.is_some() { super::lossy_source(s.doc()?, p) } else { None };
    let selected = selected(s, p, path)?;
    let Selected { f, params, doc, links, .. } = &selected;
    let lossy = lossy.map(|source| source.writing(Some(f.id)));
    // A native file goes into the file at `path` as it is encoded.
    if let Some(path) = path.filter(|_| writes_native(f)) {
        let (enc, size) = write_native(path, doc, f, params, links.base(), lossy.as_ref().map(|source| (source, C)))?;
        return Ok(merge(json!({ "path": path, "bytes": size }), selected.reply(enc.notes())));
    }
    // The encoder's warnings (options accepted but not applied, features approximated or left
    // out), as document.export reports them.
    let (bytes, warnings) = encode_with_warnings_and_base(doc, f.id, params, links.base())?;
    if path.is_none() && f.raster {
        check_reply(bytes.len() as u64, 0)?;
    }
    write_kept_or_return(path, &bytes, selected.reply(warnings), lossy.as_ref(), C)
}

/// The command that writes the selection alone ([`export_selection`]).
const EXPORT_SELECTION: &str = "document.exportSelection";

/// What `document.exportSelection` encodes.
struct Selected {
    f: &'static Format,
    /// The options of the command as the encoder takes them.
    params: Value,
    /// The selected objects alone, on one artboard of their own.
    doc: Document,
    /// Where the links of the objects are looked for from: the document they are in.
    links: LinkPaths,
    bounds: craft_geom::Rect,
    /// Whether measuring the selection used an outline that kept its inner lobes.
    lobe_fallback: bool,
    /// The warning when the crop was measured with clipping paths open.
    opened_clips: Option<&'static str>,
    /// The notes on options that the format doesn't read.
    unused: Vec<String>,
}

impl Selected {
    /// `warnings`, the encoder's, with the notes from before it ran.
    fn notes(&self, mut warnings: Vec<String>) -> Vec<String> {
        let measured = self.lobe_fallback.then_some(STROKE_OUTLINE_LOBES).into_iter().chain(self.opened_clips);
        for note in measured.chain(self.unused.iter().map(String::as_str)) {
            if !warnings.iter().any(|w| w == note) {
                warnings.push(note.to_owned());
            }
        }
        warnings
    }

    /// The command's reply without the file: the format, the notes ([`Self::notes`]) and the bounds.
    fn reply(&self, warnings: Vec<String>) -> Value {
        let b = self.bounds;
        json!({ "format": self.f.id, "warnings": self.notes(warnings), "bounds": [b.x0, b.y0, b.width(), b.height()] })
    }
}

/// The selection as `document.exportSelection` with params `p` encodes it, for a file at `path` when
/// there is one, with the params checked.
fn selected(s: &Session, p: &Value, path: Option<&str>) -> Result<Selected> {
    const C: &str = EXPORT_SELECTION;
    let f = writable(C, text_param(p, "format", C)?, path)?;
    if f.id == "eps" {
        super::eps::check_scoped_export(p, C)?;
    }
    let unused = unused_option_notes(C, f, p);
    let expanded = expand_export_presets(s, C, f, p)?;
    let p = with_black_output(s, C, &expanded)?;
    // The selection is written on one artboard of its own, whatever `p` picks. The checks read the
    // options the file is written with.
    let p = selection_page_params(C, f, &p)?;
    check_linked_scripts(C, f.id, s.doc()?, &p)?;
    let st = s.doc()?;
    let ((selection, lobe_fallback), opened_clips) =
        crate::cmd::rasterfx::with_opened_clip_warning(|| with_lobe_fallback(|| selection_doc(st, C, f.id)));
    let (d, bounds) = selection?;
    // The selected objects' links are looked for from the document they are in.
    let links = LinkPaths::of(st);
    check_images_in(C, f.id, &d, links.base(), &p)?;
    let doc = for_format(C, f, &p, &d).unwrap_or(d);
    let mut p = p;
    name_for_exporter(f, &mut p, &export_reply_name(st, &doc, f.extensions[0]));
    Ok(Selected { f, params: p, doc, links, bounds, lobe_fallback, opened_clips, unused })
}

impl Session {
    /// Runs `document.exportSelection`. For a native format with no `path`, calls `open` after
    /// preparing the selection and encodes into the resulting writer. Returns the writer and the
    /// reply with the byte count and warnings, omitting `dataBase64`. Other requests run as in
    /// [`Self::execute`] and return `None` for the writer.
    pub fn export_native_selection<W: std::io::Write>(
        &mut self,
        params: &Value,
        open: impl FnOnce() -> std::io::Result<W>,
    ) -> Result<(Value, Option<W>)> {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        let _layouts = vectorcraft_text::OutputLayouts::begin();
        let mut writer = None;
        let reply = self.execute_with(EXPORT_SELECTION, params, |s, spec, p| {
            if !returns_native(p)? {
                return crate::cmd::run_spec(s, spec, p);
            }
            let selected = selected(s, p, None)?;
            let Selected { f, params, doc, links, .. } = &selected;
            let mut out = open().map_err(|e| crate::EngineError::Other(e.to_string()))?;
            let (enc, size) = encode_native_into(&mut out, doc, f, params, links.base())?;
            writer = Some(out);
            Ok(merge(json!({ "bytes": size }), selected.reply(enc.notes())))
        })?;
        Ok((reply, writer))
    }

    /// Runs `document.exportSelection` up to its encoder. For a native format with no `path`, returns
    /// the format and the selection to write with [`NativeSelection::write_with`]: nothing is encoded
    /// yet, and the command's journal entry is taken back ([`NativeSelection::step`]). Other requests
    /// run as in [`Self::execute`] and return `None` for the selection.
    pub fn prepare_native_selection(&mut self, params: &Value) -> Result<(Value, Option<NativeSelection>)> {
        // Wait until the provisional entry is taken back before trimming entries or take-back info.
        let at = self.journal.len();
        self.journal.defer_trim(true);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut prepared = None;
            let reply = self.execute_with(EXPORT_SELECTION, params, |s, spec, p| {
                if !returns_native(p)? {
                    return crate::cmd::run_spec(s, spec, p);
                }
                let selected = selected(s, p, None)?;
                let reply = json!({ "format": selected.f.id });
                prepared = Some(NativeSelection { selected, step: None });
                Ok(reply)
            })?;
            if let Some(prepared) = &mut prepared {
                prepared.step = self.take_back_journaled(at, EXPORT_SELECTION);
            }
            Ok((reply, prepared))
        }));
        self.journal.defer_trim(false);
        match result {
            Ok(reply) => reply,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

/// Whether `document.exportSelection` with params `p` makes a native file for its caller to write.
fn returns_native(p: &Value) -> Result<bool> {
    let path = text_param(p, "path", EXPORT_SELECTION)?;
    Ok(path.is_none() && writes_native(writable(EXPORT_SELECTION, text_param(p, "format", EXPORT_SELECTION)?, None)?))
}

/// A selection ready to be written in a native format ([`Session::prepare_native_selection`]).
pub struct NativeSelection {
    selected: Selected,
    /// The params the command was journaled with, to journal with the file once it is written
    /// ([`Session::journal_written`]); `None` when it was not journaled.
    pub step: Option<Value>,
}

impl NativeSelection {
    /// Writes the selection through `stream` into the file at `path` as it is encoded, with `check`
    /// as in [`write_native_with`] → the command's reply with the byte count and the warnings.
    pub fn write_with(&self, path: &str, stream: super::StreamWrite, check: &dyn Fn() -> Result<()>) -> Result<Value> {
        let Selected { f, params, doc, links, .. } = &self.selected;
        let (enc, size) = write_native_with(path, stream, doc, f, params, links.base(), check)?;
        Ok(merge(json!({ "bytes": size }), self.selected.reply(enc.notes())))
    }
}

/// File → Save for Office Documents: one artboard as a PNG at `ppi`, on white unless
/// `transparent`, with the encoder's warnings.
pub(super) fn export_for_office(s: &mut Session, p: &Value) -> Result<Value> {
    super::over_own_file_at(s, p, |s| write_for_office(s, p))
}

/// [`export_for_office`] while the document's own file is compared before it is replaced.
fn write_for_office(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.exportForOffice";
    let path = text_param(p, "path", C)?;
    if let Some(path) = path {
        super::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let ppi = number_or(p, "ppi", 150.0, C)?;
    let transparent = switch_or(p, "transparent", false, C)?;
    let doc = &s.doc()?.doc;
    let artboard = match p.get("artboard") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(C, "artboard is a 0-based index"))?,
    };
    if artboard >= doc.artboards.len() {
        return Err(bad(C, format!("no artboard {artboard} (0-based; the document has {})", doc.artboards.len())));
    }
    let background = if transparent { "transparent" } else { "white" };
    let rich_black = switch_or(p, "richBlack", s.prefs.black_output == "rich", C)?;
    let opts = json!({ "ppi": ppi, "background": background, "artboard": artboard, "richBlack": rich_black });
    let (bytes, warnings) = encode_with_warnings_and_base(doc, "png", &opts, crate::cmd::links::LinkBase::of(s.doc()?))?;
    let (width, height) = png_dimensions(&bytes);
    let reply = json!({ "width": width, "height": height, "warnings": warnings });
    let lossy = super::lossy_source(s.doc()?, p).map(|source| source.writing(Some("png")));
    write_kept_or_return(path, &bytes, reply, lossy.as_ref(), C)
}

/// The pixel dimensions from the header of an encoded PNG.
pub(crate) fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    let side = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_be_bytes);
    (side(16), side(20))
}

#[cfg(test)]
mod placement_tests {
    use super::{EffectsOffSymbols, PlacedCounts, PlacedInstances, placement_count, with_art_of_instances, with_effects_off, with_stored_as_symbols};
    use craft_geom::{Affine, FillRule, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::repeater::BoundaryDistortion;
    use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, OpacityMask, RepeatKind, RepeatSpec, Symbol};

    /// A Repeater whose copies are not distorted lays them out in the outline that its boundary had with its effects, also
    /// when it is measured without effects. One that distorts them draws them without the distortion then.
    #[test]
    fn a_repeater_without_its_effects_keeps_the_outline_it_lays_its_copies_out_in() {
        let square = |id, side| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default()));
        let outline = (shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), FillRule::NonZero);
        let stored = Some(Box::new(BoundaryDistortion { outline: Some(outline), effects: vec![] }));
        for (distorted, want) in [(false, &stored), (true, &None)] {
            let mut spec = RepeatSpec::repeater(vec![square(1, 5.0)], square(2, 40.0));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            (grid.distorted, grid.boundary_distortion) = (distorted, stored.clone());
            let off = with_effects_off(&Node::new(NodeId(3), NodeKind::Repeat(spec)), &EffectsOffSymbols::default());
            let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) = &off.kind else { panic!("a Repeater") };
            assert_eq!(&grid.boundary_distortion, want, "distorted {distorted}");
        }
    }

    /// A group of two objects that share an opacity mask with `art`.
    fn with_shared_mask(art: Arc<Node>) -> Arc<Node> {
        let mask = OpacityMask { art, ..OpacityMask::new(Node::group(NodeId(0), vec![]), true) };
        let first = Node::group(NodeId(1), vec![]).with_mask(Some(Box::new(mask.clone())));
        let second = Node::group(NodeId(2), vec![]).with_mask(Some(Box::new(mask)));
        Arc::new(Node::group(NodeId(3), vec![Arc::new(first), Arc::new(second)]))
    }

    /// The objects in the stored art of one symbol get ids of their own, and each of them its own copy of a mask that it
    /// shares. Art that would hold more objects than the limit with these copies stays as it is.
    #[test]
    fn stored_art_with_nested_shared_masks_gets_new_ids_only_within_the_limit() {
        // One more mask makes 2 * n + 3 objects of n.
        let nested = |masks: u32| (0..masks).fold(Arc::new(Node::group(NodeId(0), vec![])), |art, _| with_shared_mask(art));
        let (small, large) = (nested(2), nested(16));
        assert_eq!((small.count_with_masks(), large.count_with_masks()), (13, 262_141));
        assert!(large.count_with_masks() > PlacedCounts::MOST);

        let doc = with_stored_as_symbols(Document::new(100.0, 100.0), vec![small, large.clone()]);
        let [small, kept] = doc.symbols.as_slice() else { panic!("{} symbols", doc.symbols.len()) };
        assert!(Arc::ptr_eq(&kept.art, &large), "the large art is not copied");
        let mut ids = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&small.art, &mut |n| ids.push(n.id));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 13, "each object has an id of its own");
    }

    #[test]
    fn placement_count_stops_at_the_limit_for_nested_shared_masks() {
        let mut art = with_shared_mask(Arc::new(Node::group(NodeId(0), vec![])));
        let count = art.count_with_masks() as u64;
        assert_eq!(placement_count(&art, count), Some(count));
        assert_eq!(placement_count(&art, count - 1), None);

        for _ in 1..30 {
            art = with_shared_mask(art);
        }
        assert_eq!(placement_count(&art, PlacedInstances::MOST), None);
    }

    /// Instances that draw the same art share one symbol of it, and each keeps its place. An instance that only
    /// moves its symbol keeps it, and so does one of a symbol without an object that is looked for.
    #[test]
    fn instances_that_draw_the_same_art_share_a_symbol_of_it() {
        let mut doc = Document::new(100.0, 100.0);
        for name in ["Marked", "Plain"] {
            let mut art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
            art.name = Some(name.into());
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let layer = doc.layers[0].id;
        let instances = [("Marked", 2.0, 5.0), ("Marked", 2.0, 40.0), ("Marked", 1.0, 70.0), ("Plain", 2.0, 0.0)];
        for (at, (symbol, scale, x)) in instances.into_iter().enumerate() {
            let xf = Affine::translate((x, 0.0)) * Affine::scale(scale);
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
            doc.insert(Some(layer), at, instance).unwrap();
        }

        let drawn = with_art_of_instances(&doc, |n| n.name.as_deref() == Some("Marked"));
        let [_, _, made] = drawn.symbols.as_slice() else { panic!("{} symbols", drawn.symbols.len()) };
        assert_eq!(made.art.geometric_bounds(), Some(Rect::new(0.0, 0.0, 20.0, 20.0)), "the art at the size of the instances");
        let placed = drawn.layers[0].children().unwrap().iter().map(|n| match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => (symbol.as_str(), xf.as_coeffs()),
            kind => panic!("{kind:?}"),
        });
        let (made, moved) = (made.name.as_str(), |x: f64| [1.0, 0.0, 0.0, 1.0, x, 0.0]);
        let plain = ("Plain", [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        assert_eq!(placed.collect::<Vec<_>>(), [(made, moved(5.0)), (made, moved(40.0)), ("Marked", moved(70.0)), plain]);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn svg_selection_export_does_not_open_a_writer() {
        let mut s = Session::new();
        s.add_document(Document::new(100.0, 100.0), None);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let (reply, writer) = s
            .export_native_selection(&json!({"format": "svg"}), || -> std::io::Result<Vec<u8>> {
                Err(std::io::Error::other("could not open writer"))
            })
            .unwrap();
        assert!(writer.is_none());
        assert_eq!(reply["format"], "svg");
        assert!(reply["dataBase64"].as_str().is_some_and(|data| !data.is_empty()));
    }

    /// A symbol that only a disabled opacity mask places is not used, in the artwork or in the art of another symbol. With the
    /// mask turned on it is.
    #[test]
    fn a_symbol_only_in_a_disabled_mask_is_unused() {
        use vectorcraft_doc::{OpacityMask, Symbol};

        let place = |name: &str| NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() };
        let square = || NodeKind::Path {
            path: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
            rule: Default::default(),
            live: None,
            clipping: false,
            guide: false,
        };
        for (disabled, expected) in [(true, vec!["Shown"]), (false, vec!["Shown", "Masked", "Inner"])] {
            let mut doc = Document::new(100.0, 100.0);
            let masked = |d: &mut Document, name: &str| {
                let mut n = Node::new(d.alloc_id(), square());
                let mut mask = OpacityMask::new(Node::new(d.alloc_id(), place(name)), true);
                mask.disabled = disabled;
                n.extras_mut().mask = Some(Box::new(mask));
                n
            };
            for (name, inner) in [("Shown", Some("Inner")), ("Masked", None), ("Inner", None), ("Unplaced", None)] {
                let art = inner.map_or_else(|| Node::new(NodeId(900), square()), |inner| masked(&mut doc, inner));
                doc.symbols.push(Symbol { name: name.into(), art: art.into(), dynamic: false });
            }
            let layer = doc.layers[0].id;
            let shown = Node::new(doc.alloc_id(), place("Shown"));
            doc.insert(Some(layer), 0, shown).unwrap();
            let n = masked(&mut doc, "Masked");
            doc.insert(Some(layer), 1, n).unwrap();

            let used = without_unused_resources(&doc, HiddenArtwork::Omitted).unwrap();
            assert_eq!(used.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), expected, "disabled: {disabled}");
            assert_eq!(used.layers, doc.layers, "the artwork stays");
        }
    }

    /// A prepared selection may not be written after all, so preparing it lets no earlier journal
    /// entry go, however full the journal is, and leaves no entry of its own.
    #[test]
    fn preparing_a_native_selection_keeps_the_journal() {
        use crate::journal::{Journal, LiveTakeBack};

        let mut s = Session::new();
        s.add_document(Document::new(100.0, 100.0), None);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        while s.journal.len() < Journal::MAX_ENTRIES + Journal::MAX_ENTRIES / 4 {
            s.journal.push(("select.all".into(), json!({})));
        }
        let at = s.journal.len() - Journal::MIN_ENTRIES;
        let live = LiveTakeBack {
            doc_uid: 0,
            reverts: 0,
            recorded: vectorcraft_doc::RecordedEntry { id: None, evicted: Vec::new() },
            previous_stroke: None,
        };
        s.journal.set_live(at, Some(live.clone()));
        let before = (s.journal.first_kept(), s.journal.len(), s.journal.held());
        let (reply, selection) = s.prepare_native_selection(&json!({"format": "vectorcraft"})).unwrap();
        assert_eq!(reply["format"], "vectorcraft");
        assert_eq!(selection.unwrap().step.unwrap()["format"], "vectorcraft");
        assert_eq!((s.journal.first_kept(), s.journal.len(), s.journal.held()), before);
        assert_eq!(s.journal.take_live(at), Some(live));
    }

    /// An encoder that panics part way leaves the file as it was and no temporary file behind, and
    /// its panic goes on.
    #[test]
    fn a_panic_while_a_file_is_streamed_leaves_no_temporary_file() {
        let dir = vectorcraft_testkit::TempDir::new("native-export-panic");
        let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
        std::fs::write(&path, b"before").unwrap();
        let caught = crate::guard::catch_panic(|| {
            super::super::save::stream_file(&path, &mut |p, fill| super::super::write_file_with(p, fill), |w| -> Result<()> {
                w.write_all(b"half").unwrap();
                panic!("boom")
            })
        });
        assert_eq!(caught.err().as_deref(), Some("boom"));
        assert_eq!(std::fs::read(&path).unwrap(), b"before");
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1, "a temporary file was left behind");
    }

    #[test]
    fn a_second_fill_after_a_panic_does_not_run_the_encoder_again() {
        let mut calls = 0;
        let caught = crate::guard::catch_panic(|| {
            super::super::save::stream_file(
                "a.vectorcraft",
                &mut |_, fill| {
                    let _ = fill(&mut std::io::sink());
                    let _ = fill(&mut std::io::sink());
                    Ok(())
                },
                |_| {
                    calls += 1;
                    if calls == 1 {
                        panic!("boom");
                    }
                    Ok(())
                },
            )
        });
        assert_eq!(caught.err().as_deref(), Some("boom"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_second_fill_keeps_the_first_check_refusal() {
        let calls = std::cell::Cell::new(0);
        let check = || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { Err(crate::EngineError::Cancelled) } else { Ok(()) }
        };
        let doc = Document::new(100.0, 100.0);
        let format = super::super::format("vectorcraft").unwrap();
        let written = write_native_with(
            "a.vectorcraft",
            &mut |_, fill| {
                let _ = fill(&mut std::io::sink());
                fill(&mut std::io::sink()).map_err(|e| crate::EngineError::Other(e.to_string()))
            },
            &doc,
            format,
            &json!({"preview": false}),
            LinkBase::default(),
            &check,
        );
        assert!(matches!(written, Err(crate::EngineError::Other(message)) if message == crate::EngineError::Cancelled.to_string()));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn encode_native_into_refuses_png_without_writing() {
        let doc = Document::new(100.0, 100.0);
        let format = super::super::format("png").unwrap();
        let mut out = Vec::new();
        assert!(encode_native_into(&mut out, &doc, format, &json!({}), LinkBase::default()).is_err());
        assert!(out.is_empty());
    }

    /// A writer that takes no bytes is a write failure, with the same message for a write that the
    /// stream buffers and for one larger than its buffer, never an error of the encoder.
    #[test]
    fn a_writer_that_takes_nothing_fails_the_same_for_every_size() {
        struct TakesNothing;
        impl std::io::Write for TakesNothing {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Ok(0)
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let failure = |size: usize| {
            let encode = |w: &mut dyn std::io::Write| -> Result<()> {
                w.write_all(&vec![0; size]).map_err(|_| crate::EngineError::Other("encoder".to_owned()))
            };
            super::super::save::stream_to(&mut TakesNothing, encode).unwrap_err().to_string()
        };
        let buffered = failure(5);
        assert_ne!(buffered, "encoder");
        assert_eq!(failure(1 << 20), buffered);
    }

    /// Moves `link` to lead to `to` with each write.
    struct MovesLink<'a> {
        inner: &'a mut dyn std::io::Write,
        link: &'a std::path::Path,
        to: &'a std::path::Path,
    }

    impl std::io::Write for MovesLink<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            std::fs::remove_file(self.link)?;
            std::os::unix::fs::symlink(self.to, self.link)?;
            self.inner.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    /// A native export through a link that leads to the file that reading left things out of is
    /// refused, also when the link comes to lead there, or away from it, while the file is written.
    #[test]
    fn a_link_moved_while_a_native_file_is_written_does_not_replace_a_lossy_source() {
        let dir = vectorcraft_testkit::TempDir::new("native-export-link");
        let (source, other, link) = (dir.join("source.vectorcraft"), dir.join("other.vectorcraft"), dir.join("link.vectorcraft"));
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&other, b"other").unwrap();
        let mut s = Session::new();
        s.add_document(Document::new(100.0, 100.0), None);
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(source.to_string_lossy().into_owned());
        st.import_losses = vec!["hidden layers".to_owned()];
        let lossy = super::super::lossy_source(st, &json!({})).unwrap();
        let doc = Document::new(100.0, 100.0);
        let format = super::super::format("vectorcraft").unwrap();
        let path = link.to_string_lossy();
        let check = || super::super::check_files_not_lossy_overwrite(&lossy, [&*path], "document.export");
        for (from, to) in [(&source, &other), (&other, &source)] {
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(from, &link).unwrap();
            let written = write_native_with(
                &path,
                &mut |path, fill| super::super::write_file_with(path, &mut |w| fill(&mut MovesLink { inner: w, link: &link, to })),
                &doc,
                format,
                &json!({"preview": false}),
                LinkBase::default(),
                &check,
            );
            assert!(written.is_err_and(|e| e.to_string().contains("acknowledgeLoss")), "{from:?} to {to:?}");
            assert_eq!(std::fs::read(&source).unwrap(), b"source");
            assert_eq!(std::fs::read(&other).unwrap(), b"other");
        }
    }
}
