//! What the PDF writer has no operators for — optional content (PDF layers), overprint and
//! invisible text — drawn as form XObjects of their own (without a transparency group, so they
//! draw as if in place), each starting with a mark: an empty clip whose first point says what the
//! form is. Marked forms also stay apart (the writer shares identical forms). [`finish`] completes
//! them in the written file: a layer's form is drawn as the layer's optional content (`/OC …
//! BDC`), an overprinting form sets a graphics state that overprints first, and the text of an
//! invisible form is drawn in rendering mode 3 (neither filled nor stroked). It also removes the
//! marks, so no form keeps an empty clip far off the page (#2181). Tiling pattern cells use marks to
//! turn overprinting on or off at the start of the cell, or of the form that holds what it draws.

use std::collections::{HashMap, HashSet};
use std::io::Read;

use craft::pdf::write::backend as krilla;
use krilla::geom::PathBuilder;
use krilla::graphic::Graphic;

use vectorcraft_doc::{Document, Node, NodeKind};

use crate::encrypt::{Lexer, Obj, StreamSpans, Tok, int, stream_spans};
use crate::output::{deflate, text_string};
use crate::patch::{Patch, Xref};
use crate::surface::{Surface, affine};
use crate::{PdfError, PdfSettings, Standard};

/// What a marked form is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// The art of layer `i` of [`pdf_layers`].
    Layer(usize),
    /// A fill or stroke that overprints.
    Overprint,
    /// A pattern cell or its content form that disables inherited overprinting.
    KnockOut,
    /// Text that draws nothing (rendering mode 3): characters with neither fill nor stroke.
    Invisible,
}

/// A layer written as a PDF layer (an optional content group).
pub(crate) struct PdfLayer<'a> {
    pub node: &'a Node,
    /// Its parent layer's index in [`pdf_layers`] (none for a top-level layer).
    pub parent: Option<usize>,
}

/// Collects layers before their sublayers, in paint order (bottom first). A clipping group directly
/// inside a layer contributes its direct sublayers, unless it is hidden: its art is not written. Skips
/// the clipping path of clipping groups and clipping layers because it has no layer form. Omits
/// template layers and their contents.
pub(crate) fn pdf_layers(doc: &Document) -> Vec<PdfLayer<'_>> {
    fn add<'a>(n: &'a Node, parent: Option<usize>, out: &mut Vec<PdfLayer<'a>>) {
        let NodeKind::Layer { template: false, .. } = &n.kind else { return };
        let i = out.len();
        out.push(PdfLayer { node: n, parent });
        for child in n.children_over_clipping_path().skip(usize::from(n.clips())) {
            if let NodeKind::Group { clip: true, .. } = &child.kind {
                for member in child.children_over_clipping_path().skip(1).filter(|_| child.visible) {
                    add(member, Some(i), out);
                }
            } else {
                add(child, Some(i), out);
            }
        }
    }
    let mut out = vec![];
    for layer in &doc.layers {
        add(layer, None, &mut out);
    }
    out
}

/// The x coordinate of a layer mark's first point (its y is the layer index).
const LAYER_X: i32 = -32000;
/// The x coordinate of an overprint mark's first point.
const OVERPRINT_X: i32 = -32001;
/// The x coordinate of an invisible text mark's first point.
const INVISIBLE_X: i32 = -32002;
/// The x coordinate of a knockout mark's first point in a pattern cell or its content form.
const KNOCKOUT_X: i32 = -32003;

impl Mark {
    fn at(self) -> (f32, f32) {
        match self {
            // Exact in `f32` up to 2^24 layers.
            Self::Layer(i) => (LAYER_X as f32, i as f32),
            Self::Overprint => (OVERPRINT_X as f32, 0.0),
            Self::KnockOut => (KNOCKOUT_X as f32, 0.0),
            Self::Invisible => (INVISIBLE_X as f32, 0.0),
        }
    }
}

/// Draw `draw` as a form of its own, marked `mark`.
pub(crate) fn form(s: &mut Surface, mark: Mark, draw: impl FnOnce(&mut Surface)) {
    let (x, y) = mark.at();
    marked(s, mark, [(x + 1.0, y), (x + 1.0, y + 1.0)], draw);
}

/// Draw `draw` (the art of layer `i` of [`pdf_layers`]) as a form of its own, marked as the
/// layer's. The mark's other two points are the corners of the form's box, which [`finish`] writes:
/// `area`, the part of the page that the layer paints in (in the drawing space of `s`), rounded
/// outwards to whole units and at least one unit wide and high.
pub(crate) fn layer_form(s: &mut Surface, i: usize, area: craft_geom::Rect, draw: impl FnOnce(&mut Surface)) {
    // The art and its box move into page space together.
    let transform = affine(s.group_transform());
    let [.., x, y] = transform.as_coeffs();
    let rounding = x.abs().max(y.abs()) * f64::from(f32::EPSILON);
    let grow = if rounding >= 0.01 { rounding } else { 0.0 };
    // Its corners as the file writes them, where they are nearer.
    let single = |v: f64| f64::from(v as f32);
    let written = craft_geom::Rect::new(single(area.x0), single(area.y0), single(area.x1), single(area.y1));
    let area = transform.transform_rect_bbox(area.union(written)).inflate(grow, grow);
    let (x0, y0) = ((area.x0 + BOX_SLACK).floor(), (area.y0 + BOX_SLACK).floor());
    let (x1, y1) = ((area.x1 - BOX_SLACK).ceil().max(x0 + 1.0), (area.y1 - BOX_SLACK).ceil().max(y0 + 1.0));
    marked(s, Mark::Layer(i), [(x0 as f32, y0 as f32), (x1 as f32, y1 as f32)], draw);
}

/// How far past a whole unit the edge of a layer's box can lie and still be rounded to it: a rounding
/// error of the measuring, far below the precision of the numbers in the file.
const BOX_SLACK: f64 = 1e-6;

/// Draw `draw` as a form of its own, marked `mark`: an empty clip from the mark's first point
/// through `rest`.
fn marked(s: &mut Surface, mark: Mark, rest: [(f32, f32); 2], draw: impl FnOnce(&mut Surface)) {
    started_form(s, |fs| write_mark(fs, mark, rest), draw);
}

/// Draw `draw` as a form of its own, which is no transparency group: it paints the same as it does
/// without the form, and has resources of its own.
pub(crate) fn plain_form(s: &mut Surface, draw: impl FnOnce(&mut Surface)) {
    started_form(s, |_| {}, draw);
}

/// Draw `draw` as a form that begins with what `start` writes in the form's own space.
fn started_form(s: &mut Surface, start: impl FnOnce(&mut Surface), draw: impl FnOnce(&mut Surface)) {
    let (transform, compositing, split) = (s.group_transform(), s.compositing(), s.splits_resources());
    let mut sb = s.stream_builder();
    let mut fs = Surface::form(sb.surface(), compositing, split);
    start(&mut fs);
    fs.push_transform(&transform);
    draw(&mut fs);
    fs.pop();
    fs.finish();
    let stream = sb.finish();
    s.push_transform(&transform.invert().unwrap_or_default());
    s.draw_graphic(Graphic::new(stream, false));
    s.count_resources(1);
    s.pop();
}

/// Mark a tiling pattern cell to set its overprint state before drawing. A cell inherits the graphics
/// state that the surrounding stream starts with (ISO 32000-1, 8.7.3.1).
pub(crate) fn mark_cell(cell: &mut Surface, overprint: bool) {
    let mark = if overprint { Mark::Overprint } else { Mark::KnockOut };
    let (x, y) = mark.at();
    write_mark(cell, mark, [(x + 1.0, y), (x + 1.0, y + 1.0)]);
}

/// Start stream `s` with `mark`: an empty clip from the mark's first point through `rest`. The drawing
/// space of the stream is its own, so the points are written as they are.
fn write_mark(s: &mut Surface, mark: Mark, rest: [(f32, f32); 2]) {
    let (x, y) = mark.at();
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    for (x, y) in rest {
        pb.line_to(x, y);
    }
    pb.close();
    if let Some(p) = pb.finish() {
        s.push_clip_path(&p, &krilla::paint::FillRule::NonZero);
        s.pop();
    }
}

// ---------- finishing the written file ----------

/// The resource name of the overprinting graphics state.
const OVERPRINT_GS: &str = "VCop";
/// The prefix of the resource names of the layers' optional content groups (then the index).
const LAYER_OC: &str = "VCoc";
/// The most bytes of a form's content read to find its mark (a layer's mark holds four more
/// numbers of up to 11 characters each).
const HEAD: u64 = 128;

fn bad(why: &str) -> PdfError {
    PdfError::Write(format!("can't write PDF layers, overprint or invisible text: {why}"))
}

/// An object of the written file with a dictionary, and its stream's [`StreamSpans`].
pub(crate) struct Object<'a> {
    pub dict: Obj<'a>,
    stream: Option<StreamSpans>,
}

impl Object<'_> {
    /// The stream's data, decoded (Flate or none), at most `limit` bytes.
    pub fn data(&self, pdf: &[u8], limit: u64) -> Option<Vec<u8>> {
        let (_, (start, end)) = self.stream?;
        let data = pdf.get(start..end)?;
        let mut out = vec![];
        match self.dict.get(b"Filter") {
            None => out.extend_from_slice(data.get(..usize::try_from(limit).unwrap_or(usize::MAX).min(data.len()))?),
            Some(Obj::Name(b"FlateDecode")) => {
                flate2::read::ZlibDecoder::new(data).take(limit).read_to_end(&mut out).ok()?;
            }
            Some(_) => return None,
        }
        Some(out)
    }

    /// Replace the stream's data with `content` (compressed as before).
    pub fn rewrite(&self, patch: &mut Patch, content: &[u8]) -> Result<(), PdfError> {
        let ((len_start, len_end), (start, end)) = self.stream.ok_or_else(|| bad("a content stream isn't a stream"))?;
        let data = if self.dict.get(b"Filter").is_some() { deflate(content).map_err(|e| bad(&e.to_string()))? } else { content.to_vec() };
        patch.replace(len_start, len_end, data.len().to_string().into_bytes());
        patch.replace(start, end, data);
        Ok(())
    }

    /// The mark of a form or tiling pattern cell.
    fn mark(&self, pdf: &[u8]) -> Option<Mark> {
        let cell = self.dict.get(b"TilingType").is_some();
        if !cell && self.dict.name(b"Subtype") != Some(b"Form") {
            return None;
        }
        let head = self.data(pdf, HEAD)?;
        let mut lx = Lexer::at(&head, 0);
        let mut word = || match lx.next() {
            Some((Tok::Word(w), ..)) => Some(w),
            _ => None,
        };
        let [Some(b"q"), Some(x), Some(y), Some(b"m")] = [(); 4].map(|_| word()) else { return None };
        let [Some(x0), Some(y0), Some(b"l"), Some(x1), Some(y1), Some(b"l"), Some(b"h"), Some(b"W"), Some(b"n")] = [(); 9].map(|_| word()) else {
            return None;
        };
        let (Tok::Word(b"Q"), _, end) = lx.next()? else { return None };
        // The read limit can cut a longer token just after its initial Q.
        if end as u64 == HEAD {
            return None;
        }
        let (x, y) = (int(x)?, int(y)?);
        let mark = match x {
            _ if x == i64::from(OVERPRINT_X) && y == 0 => Some(Mark::Overprint),
            _ if x == i64::from(KNOCKOUT_X) && y == 0 => Some(Mark::KnockOut),
            _ if cell => None,
            _ if x == i64::from(LAYER_X) => usize::try_from(y).ok().map(Mark::Layer),
            _ if x == i64::from(INVISIBLE_X) && y == 0 => Some(Mark::Invisible),
            _ => None,
        }?;
        let number = |w| std::str::from_utf8(w).ok()?.parse::<f64>().ok().filter(|v| v.is_finite());
        let rest = [number(x0)?, number(y0)?, number(x1)?, number(y1)?];
        let (x, y) = mark.at();
        (matches!(mark, Mark::Layer(_)) || rest == [f64::from(x + 1.0), f64::from(y), f64::from(x + 1.0), f64::from(y + 1.0)]).then_some(mark)
    }

    /// The box that the mark of a layer's form gives ([`layer_form`]), as a PDF rectangle.
    fn layer_box(&self, pdf: &[u8]) -> Option<[i64; 4]> {
        let head = self.data(pdf, HEAD)?;
        let mut lx = Lexer::at(&head, 0);
        let mut word = || match lx.next() {
            Some((Tok::Word(w), ..)) => Some(w),
            _ => None,
        };
        let words = [(); 10].map(|_| word());
        let [Some(b"q"), _, _, Some(b"m"), x0, y0, Some(b"l"), x1, y1, Some(b"l")] = words else { return None };
        Some([x0.and_then(int)?, y0.and_then(int)?, x1.and_then(int)?, y1.and_then(int)?])
    }
}

/// `content` (a marked form's) without its mark: what follows the mark's `Q`.
fn unmarked(content: &[u8]) -> Option<&[u8]> {
    let mut lx = Lexer::at(content, 0);
    while let Some((tok, _, end)) = lx.next() {
        if let Tok::Word(b"Q") = tok {
            let rest = content.get(end..)?;
            return rest.get(rest.iter().take_while(|c| c.is_ascii_whitespace()).count()..);
        }
    }
    None
}

/// The objects of the written file that have a dictionary, by number.
pub(crate) fn objects<'a>(pdf: &'a [u8], xref: &Xref) -> HashMap<u32, Object<'a>> {
    (1..xref.count())
        .filter_map(|n| {
            let n = u32::try_from(n).ok()?;
            let mut lx = Lexer::at(pdf, xref.offset(pdf, n)?);
            (lx.header()?.0 == n).then_some(())?;
            let dict = lx.object(0)?;
            let Obj::Dict { .. } = dict else { return None };
            let stream = stream_spans(pdf, &mut lx, &dict).ok().flatten();
            Some((n, Object { dict, stream }))
        })
        .collect()
}

/// The resource dictionary of the content of `o` (a page or a form).
pub(crate) fn resources<'o>(objects: &'o HashMap<u32, Object<'_>>, o: &'o Object<'_>) -> Option<&'o Obj<'o>> {
    match o.dict.get(b"Resources")? {
        Obj::Ref(n, _) => objects.get(n).map(|r| &r.dict),
        d => Some(d),
    }
}

/// Add `entries` (`/VCoc0 12 0 R`) to the `category` (`Properties`, `ExtGState`) of resource
/// dictionary `res`.
fn add_resources(patch: &mut Patch, res: &Obj<'_>, category: &str, entries: &str) -> Result<(), PdfError> {
    match (res.get(category.as_bytes()), res) {
        (Some(Obj::Dict { start, .. }), _) => patch.replace(start + 2, start + 2, entries.as_bytes().to_vec()),
        (None, Obj::Dict { start, .. }) => patch.replace(start + 2, start + 2, format!("/{category}<<{entries}>>").into_bytes()),
        _ => return Err(bad("unexpected resources")),
    }
    Ok(())
}

/// `content` with each `Do` of a layer's form (`forms`: its resource name → the layer) marked as
/// that layer's optional content, and the layers marked; `None` when there is none.
fn mark_layers(content: &[u8], forms: &HashMap<&[u8], usize>) -> Option<(Vec<u8>, Vec<usize>)> {
    let mut lx = Lexer::at(content, 0);
    let mut name = None;
    let mut spans = vec![];
    while let Some((tok, start, end)) = lx.next() {
        name = match tok {
            Tok::Name(n) => forms.get(n).map(|layer| (start, *layer)),
            Tok::Word(b"Do") => {
                spans.extend(name.map(|(name, layer)| (name, end, layer)));
                None
            }
            // Inline image data isn't PDF syntax (the writer writes none).
            Tok::Word(b"ID") => break,
            _ => None,
        };
    }
    if spans.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(content.len() + spans.len() * 24);
    let mut at = 0;
    for (start, end, layer) in &spans {
        out.extend_from_slice(content.get(at..*start)?);
        out.extend_from_slice(format!("/OC /{LAYER_OC}{layer} BDC ").as_bytes());
        out.extend_from_slice(content.get(*start..*end)?);
        out.extend_from_slice(b" EMC");
        at = *end;
    }
    out.extend_from_slice(content.get(at..)?);
    let mut layers: Vec<usize> = spans.iter().map(|s| s.2).collect();
    layers.sort_unstable();
    layers.dedup();
    Some((out, layers))
}

/// `content` (an invisible form's) with its text drawn in rendering mode 3: the mode set first,
/// and every mode the writer sets (it sets one for each run of glyphs) made 3. `None` when the
/// content can't be read to its end.
fn invisible_text(content: &[u8]) -> Option<Vec<u8>> {
    let mut lx = Lexer::at(content, 0);
    let mut operand = None;
    let mut modes = vec![];
    let mut read = 0;
    while let Some((tok, start, end)) = lx.next() {
        read = end;
        operand = match tok {
            Tok::Word(b"Tr") => {
                modes.extend(operand);
                None
            }
            Tok::Word(w) if int(w).is_some() => Some((start, end)),
            // Inline image data isn't PDF syntax (the writer writes none).
            Tok::Word(b"ID") => return None,
            _ => None,
        };
    }
    // The lexer also stops at a string it can't read: a mode after it would be missed.
    if !content.get(read..)?.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let mut out = Vec::with_capacity(content.len() + 8);
    out.extend_from_slice(b"3 Tr\n");
    let mut at = 0;
    for (start, end) in modes {
        out.extend_from_slice(content.get(at..start)?);
        out.push(b'3');
        at = end;
    }
    out.extend_from_slice(content.get(at..)?);
    Some(out)
}

/// Finish the marked forms of `pdf` (as [`crate::export`] writes `doc` with `set`): with
/// `layers`, each layer and sublayer (but template layers) becomes an optional content group —
/// named as the layer, off when it is hidden, not printed (`/PrintState /OFF`) when its Print
/// option is off, locked when it is locked — and the uses of its forms its optional content;
/// with `overprint`, forms and pattern cells marked to overprint get `/OP true`, `/op true`, and
/// `/OPM 1` (`/OPM 0` in PDF/A). Forms and pattern cells marked for knockout get `/OP false` and `/op false`.
/// With `invisible`, the text of the invisible forms is drawn in rendering mode 3.
pub(crate) fn finish(pdf: Vec<u8>, doc: &Document, set: &PdfSettings, layers: bool, overprint: bool, invisible: bool) -> Result<Vec<u8>, PdfError> {
    if !layers && !overprint && !invisible {
        return Ok(pdf);
    }
    let xref = Xref::read(&pdf).ok_or_else(|| bad("the written PDF has no cross-reference table"))?;
    let objects = objects(&pdf, &xref);
    let marks: HashMap<u32, Mark> = objects.iter().filter_map(|(n, o)| Some((*n, o.mark(&pdf)?))).collect();
    let mut patch = Patch::new(&xref);
    if overprint {
        let opm = u8::from(set.standard != Standard::PdfA2b);
        let on = patch.add_object(format!("<</Type/ExtGState/OP true/op true/OPM {opm}>>").into_bytes());
        let mut off = None;
        for (n, mark) in &marks {
            let (name, gs) = match mark {
                Mark::Overprint => (OVERPRINT_GS, on),
                Mark::KnockOut => ("VCko", *off.get_or_insert_with(|| patch.add_object(b"<</Type/ExtGState/OP false/op false>>".to_vec()))),
                _ => continue,
            };
            let Some(o) = objects.get(n) else { continue };
            let (Some(content), Some(res)) = (o.data(&pdf, u64::MAX), resources(&objects, o)) else {
                return Err(bad("a form or cell with an overprint mark can't be read"));
            };
            let mut new = format!("/{name} gs\n").into_bytes();
            new.extend_from_slice(unmarked(&content).ok_or_else(|| bad("a form or cell with an overprint mark can't be read"))?);
            o.rewrite(&mut patch, &new)?;
            add_resources(&mut patch, res, "ExtGState", &format!("/{name} {gs} 0 R"))?;
        }
    }
    if invisible {
        for (n, _) in marks.iter().filter(|(_, m)| **m == Mark::Invisible) {
            let Some(o) = objects.get(n) else { continue };
            let content = o.data(&pdf, u64::MAX).ok_or_else(|| bad("an invisible text form can't be read"))?;
            let text = unmarked(&content).and_then(invisible_text).ok_or_else(|| bad("an invisible text form can't be read"))?;
            o.rewrite(&mut patch, &text)?;
        }
    }
    if layers {
        let rewritten = write_layers(&pdf, &xref, &objects, &marks, &mut patch, doc, set)?;
        for (n, _) in marks.iter().filter(|(_, m)| matches!(m, Mark::Layer(_))) {
            let Some(o) = objects.get(n) else { continue };
            if !rewritten.contains(n) {
                let content = o.data(&pdf, u64::MAX).ok_or_else(|| bad("a layer's form can't be read"))?;
                o.rewrite(&mut patch, unmarked(&content).ok_or_else(|| bad("a layer's form can't be read"))?)?;
            }
            rebox(&pdf, o, &mut patch)?;
        }
    }
    let pdf = patch.apply(&pdf, &xref)?;
    // The file still is what its standard says.
    crate::pdfx::verify(&pdf, set.standard)?;
    Ok(pdf)
}

/// The optional content groups of `doc`'s layers and sublayers ([`pdf_layers`]), the uses of their
/// forms marked as their content, and the catalog's `/OCProperties`, listing sublayers under their
/// layers. Returns the content streams it rewrote (a layer's form among them without its mark).
fn write_layers(
    pdf: &[u8],
    xref: &Xref,
    objects: &HashMap<u32, Object<'_>>,
    marks: &HashMap<u32, Mark>,
    patch: &mut Patch,
    doc: &Document,
    set: &PdfSettings,
) -> Result<HashSet<u32>, PdfError> {
    // One group per layer, in paint order (bottom first).
    let layers = pdf_layers(doc);
    let mut groups: HashMap<usize, u32> = HashMap::new();
    let (mut all, mut off, mut locked) = (vec![], vec![], vec![]);
    // Each layer's sublayers, and the top-level layers, in paint order.
    let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for (i, PdfLayer { node: l, parent }) in layers.iter().enumerate() {
        let siblings = children.entry(*parent).or_default();
        siblings.push(i);
        let name = l.name.clone().unwrap_or_else(|| format!("Layer {}", siblings.len()));
        let printable = matches!(l.kind, NodeKind::Layer { printable: true, .. });
        let on = |b: bool| if b { "ON" } else { "OFF" };
        let g = patch.add_object(
            format!("<</Type/OCG/Name{}/Usage<</View<</ViewState/{}>>/Print<</PrintState/{}>>>>>>", text_string(&name), on(l.visible), on(printable))
                .into_bytes(),
        );
        groups.insert(i, g);
        all.push(g);
        if !l.visible {
            off.push(g);
        }
        if l.locked {
            locked.push(g);
        }
    }
    // Every content stream drawing layers' forms: the pages' and the forms'.
    let mut rewritten = HashSet::new();
    for (n, o) in objects {
        let content = match o.dict.get(b"Contents") {
            Some(Obj::Ref(c, _)) if o.dict.name(b"Type") == Some(b"Page") => objects.get(c).map(|o| (*c, o)),
            _ if o.dict.name(b"Subtype") == Some(b"Form") => Some((*n, o)),
            _ => None,
        };
        let (Some((number, content)), Some(res)) = (content, resources(objects, o)) else { continue };
        let Some(Obj::Dict { entries, .. }) = res.get(b"XObject") else { continue };
        let forms: HashMap<&[u8], usize> = entries
            .iter()
            .filter_map(|(name, x)| {
                let Obj::Ref(n, _) = x else { return None };
                match marks.get(n) {
                    Some(Mark::Layer(i)) if groups.contains_key(i) => Some((*name, *i)),
                    _ => None,
                }
            })
            .collect();
        if forms.is_empty() {
            continue;
        }
        let data = content.data(pdf, u64::MAX).ok_or_else(|| bad("a content stream can't be read"))?;
        // A layer's form drawing its sublayers' forms loses its own mark here too.
        let data = if marks.contains_key(&number) { unmarked(&data).ok_or_else(|| bad("a layer's form can't be read"))? } else { &data[..] };
        let Some((new, marked)) = mark_layers(data, &forms) else { continue };
        content.rewrite(patch, &new)?;
        rewritten.insert(number);
        let entries: String = marked.iter().filter_map(|i| Some(format!("/{LAYER_OC}{i} {} 0 R", groups.get(i)?))).collect();
        add_resources(patch, res, "Properties", &entries)?;
    }
    let refs = |v: &[u32]| v.iter().map(|g| format!("{g} 0 R")).collect::<Vec<_>>().join(" ");
    let mut config = format!("/Name(Layers)/Order[{}]", order(&children, &groups, None));
    if !off.is_empty() {
        config.push_str(&format!("/OFF[{}]", refs(&off)));
    }
    if !locked.is_empty() {
        config.push_str(&format!("/Locked[{}]", refs(&locked)));
    }
    // Viewers apply the print states when printing (the standards allow no automatic states).
    if set.standard == Standard::None {
        config.push_str(&format!("/AS[<</Event/Print/OCGs[{}]/Category[/Print]>>]", refs(&all)));
    }
    let root = xref.trailer_ref(pdf, b"/Root").and_then(|n| objects.get(&n));
    let Some(Object { dict: Obj::Dict { start, .. }, .. }) = root else { return Err(bad("the written PDF has no catalog")) };
    patch.replace(start + 2, start + 2, format!("/OCProperties<</OCGs[{}]/D<<{config}>>>>", refs(&all)).into_bytes());
    Ok(rewritten)
}

/// A form's box as large as a page can be, for a layer's form whose mark gives no box.
const UNBOXED: &[u8] = b"[-32767 -32767 32767 32767]";

/// The private entry that tells a layer's form in a file this app wrote from other forms: its box is
/// the size of the layer on the page, and cuts none of the layer's art when the file opens here.
pub(crate) const LAYER_FORM: &str = "VCLayer";

/// Give the layer's form `o` the box its mark gives ([`layer_form`]): a program that places the layers
/// of a file takes the box for the size of the layer (#2181, #15758). The writer's own box counts art
/// that a clip or the page's edge hides, and can miss the ends of type.
fn rebox(pdf: &[u8], o: &Object<'_>, patch: &mut Patch) -> Result<(), PdfError> {
    let Obj::Dict { start, end, .. } = o.dict else { return Err(bad("a layer's form has no dictionary")) };
    let dict = pdf.get(start..end).ok_or_else(|| bad("a layer's form can't be read"))?;
    // The writer writes the box as an array of numbers.
    let at = dict.windows(5).position(|w| w == b"/BBox").ok_or_else(|| bad("a layer's form has no box"))? + 5;
    let open = at + dict.get(at..).and_then(|d| d.iter().position(|&c| c == b'[')).ok_or_else(|| bad("a layer's form box isn't an array"))?;
    let close = open + dict.get(open..).and_then(|d| d.iter().position(|&c| c == b']')).ok_or_else(|| bad("a layer's form box isn't an array"))? + 1;
    let new = o.layer_box(pdf).map_or_else(|| UNBOXED.to_vec(), |[x0, y0, x1, y1]| format!("[{x0} {y0} {x1} {y1}]/{LAYER_FORM} true").into_bytes());
    patch.replace(start + open, start + close, new);
    Ok(())
}

/// The `/Order` entries of `parent`'s sublayers (the top-level layers for none), the top one first
/// as Layers panels list them, each followed by an array of its own sublayers when it has some.
fn order(children: &HashMap<Option<usize>, Vec<usize>>, groups: &HashMap<usize, u32>, parent: Option<usize>) -> String {
    let mut out = vec![];
    for &i in children.get(&parent).into_iter().flatten().rev() {
        let Some(g) = groups.get(&i) else { continue };
        out.push(format!("{g} 0 R"));
        if children.contains_key(&Some(i)) {
            out.push(format!("[{}]", order(children, groups, Some(i))));
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_clip_with_art_is_kept() {
        let cell =
            |content: &[u8]| Object { dict: Lexer::at(b"<< /TilingType 1 >>", 0).object(0).unwrap(), stream: Some(((0, 0), (0, content.len()))) };
        let empty = b"q -32001 0 m -32000 0 l -32000 1 l h W n Q";
        let painted = b"q -32001 0 m -32000 0 l -32000 1 l h W n -32001 0 1 1 re f Q";
        assert_eq!(cell(empty).mark(empty), Some(Mark::Overprint));
        assert_eq!(cell(painted).mark(painted), None);
    }
}
