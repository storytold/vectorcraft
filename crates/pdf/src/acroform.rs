//! Carry an interactive form through an artwork edit (ISO 32000-1 §§12.5.5, 12.5.6.19, 12.7).
//!
//! Keep only the graph rooted at /AcroForm. Widgets belong both to that graph and to the
//! pages' /Annots arrays. Cut their /P edges on input (a page would pull in the whole file)
//! and reconnect them to the new pages on output. Names, strings and encoded appearance
//! streams stay data, never PDF syntax supplied by a native document.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use craft::pdf::cos::{self, ObjRef};
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use craft_vectorcraft_format::base64;
use serde::{Deserialize, Serialize};
use vectorcraft_doc::Document;

use crate::encrypt::{Lexer, Tok};
use crate::import_color::items;
use crate::patch::Patch;
use crate::{CropTo, Opened, PdfError, Standard, linearize};

const KEY: &str = "pdfAcroForm";
const XFA: &str = "XFA forms are unsupported. PDF form fields were left out.";
const SIGNED: &str = "Digital signatures cannot survive artwork edits. PDF form fields were left out.";
/// Linked pages contain placed artwork only.
pub const LINKED_FORM_NOTE: &str = "Linked PDF pages omit interactive form fields. Open the PDF with Import PDF pages as links off to keep them.";
const UNSUPPORTED: &str = "PDF form fields were left out because this form cannot be safely copied";
const LAYOUT: &str = "keeping PDF form fields requires all pages in order, at their original size, without rotation, extra bleed or printer's marks";
// Bound both the encoded resources and the many small nodes a native file has to store.
const LIMIT: usize = 16 << 20;
const MAX_DEPTH: usize = 32;

#[derive(Serialize, Deserialize)]
pub(crate) struct Form {
    pages: Vec<Page>,
    // Object zero is the form dictionary. References are indices, independent of either PDF's numbering.
    objects: Vec<Value>,
}

#[derive(Serialize, Deserialize)]
struct Page {
    board: u32,
    size: [f64; 2],
    widgets: Vec<usize>,
}

type Entries = BTreeMap<String, Value>;

#[derive(Serialize, Deserialize)]
enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Name(String),
    Bytes(String),
    Array(Vec<Value>),
    Dict(Entries),
    Stream(Entries, String),
    Ref(usize),
}

/// Protect the original file from an overwrite that loses its fields.
pub fn is_form_loss(note: &str) -> bool {
    matches!(note, LINKED_FORM_NOTE | XFA | SIGNED | UNSUPPORTED | LAYOUT)
}

/// Does this artwork carry interactive fields from a PDF?
pub fn has_form(doc: &Document) -> bool {
    doc.unknown.contains_key(KEY)
}

/// Artwork for a selection or a PDF attachment. Keep editable values in the form alone.
pub fn without_form(doc: &Document) -> Cow<'_, Document> {
    let mut art = Cow::Borrowed(doc);
    if has_form(doc) {
        art.to_mut().unknown.remove(KEY);
    }
    art
}

/// Some writers put an empty form in every catalog.
fn form_catalog(pdf: &Pdf) -> Option<Dict<'_>> {
    let root = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id())?;
    if !root.contains_key(b"AcroForm") {
        return None;
    }
    if let Some(form) = root.get::<Dict<'_>>(b"AcroForm")
        && !form.contains_key(b"XFA")
        && let Some(fields) = form.get::<Array<'_>>(b"Fields")
        && items(&fields).next().is_none()
    {
        return None;
    }
    Some(root)
}

impl Opened {
    /// Does this PDF have an interactive form, separate from its page artwork?
    pub fn has_form(&self) -> bool {
        form_catalog(&self.pdf).is_some()
    }

    /// The PDF's fields remain authoritative when another reader edited them after export.
    pub fn restore_form(&self, doc: &mut Document, crop: CropTo, warnings: &mut Vec<String>) {
        doc.unknown.remove(KEY);
        keep(&self.pdf, doc, crop, true, warnings);
    }
}

pub(crate) fn keep(pdf: &Pdf, doc: &mut Document, crop: CropTo, all_pages: bool, warnings: &mut Vec<String>) {
    let Some(root) = form_catalog(pdf) else { return };
    let result = read(pdf, doc, crop, all_pages, &root).and_then(|form| serde_json::to_value(form).map_err(|_| UNSUPPORTED));
    match result {
        Ok(value) => {
            doc.unknown.insert(KEY.into(), value);
        }
        Err(reason) => {
            if !warnings.iter().any(|w| w == reason) {
                warnings.push(reason.into());
            }
        }
    }
}

type Read<T> = Result<T, &'static str>;

fn read(pdf: &Pdf, doc: &Document, crop: CropTo, all_pages: bool, root: &Dict<'_>) -> Read<Form> {
    let form = root.get::<Dict<'_>>(b"AcroForm").ok_or(UNSUPPORTED)?;
    if form.contains_key(b"XFA") {
        return Err(XFA);
    }
    if root.contains_key(b"Perms") || form.get::<u32>(b"SigFlags").unwrap_or_default() & 1 != 0 {
        return Err(SIGNED);
    }
    if !all_pages || crop == CropTo::Bounding || doc.artboards.len() != pdf.pages().len() {
        return Err(LAYOUT);
    }
    let mut graph = Graph::default();
    // ISO 32000-1, Table 218. Private keys could hold unrelated document data.
    let mut entries = Entries::new();
    for key in ["Fields", "NeedAppearances", "SigFlags", "CO", "DR", "DA", "Q"] {
        if let Some(item) = form.get_raw::<Object<'_>>(key) {
            entries.insert(key.into(), graph.item(item, 0)?);
        }
    }
    if !entries.contains_key("Fields") {
        return Err(UNSUPPORTED);
    }
    let mut objects = vec![Value::Dict(entries)];
    // Follow each indirect reference once, including shared resources and parent/kid cycles.
    while let Some(&id) = graph.queue.get(objects.len() - 1) {
        let obj = pdf.xref().get::<Object<'_>>(id).ok_or(UNSUPPORTED)?;
        objects.push(graph.value(obj, 0)?);
    }
    let pages = widget_pages(pdf, doc, crop, &mut graph)?;
    Ok(Form { pages, objects })
}

// Page coordinates round on write and artboards accumulate offsets as they are laid out.
fn same_size(rect: craft_geom::Rect, [width, height]: [f64; 2]) -> bool {
    (rect.width() - width).abs() < 0.001 && (rect.height() - height).abs() < 0.001
}

fn widget_pages(pdf: &Pdf, doc: &Document, crop: CropTo, graph: &mut Graph) -> Read<Vec<Page>> {
    let mut pages = vec![];
    for (page, board) in pdf.pages().iter().zip(doc.artboards.iter()) {
        let area = crate::pages::page_box(page, crop);
        let size = [area.width(), area.height()];
        if !matches!(page.rotation(), craft::pdf::syntax::page::Rotation::None)
            || page.user_unit() != 1.0
            || area.x0 != 0.0
            || area.y0 != 0.0
            || !same_size(board.rect, size)
        {
            return Err(LAYOUT);
        }
        let mut widgets = vec![];
        if let Some(annots) = page.raw().get::<Array<'_>>(b"Annots") {
            graph.charge(annots.data().len())?;
            for d in annots.iter::<Dict<'_>>().filter(|d| is_widget(d)) {
                let id = d.obj_id().ok_or(UNSUPPORTED)?;
                widgets.push(*graph.indices.get(&id).ok_or(UNSUPPORTED)?);
            }
        }
        pages.push(Page { board: board.id, size, widgets });
    }
    Ok(pages)
}

fn is_widget(d: &Dict<'_>) -> bool {
    d.get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Widget")
}

#[derive(Default)]
struct Graph {
    queue: Vec<ObjectIdentifier>,
    indices: HashMap<ObjectIdentifier, usize>,
    bytes: usize,
}

impl Graph {
    fn item(&mut self, item: MaybeRef<Object<'_>>, depth: usize) -> Read<Value> {
        self.charge(std::mem::size_of::<Value>())?;
        match item {
            MaybeRef::NotRef(obj) => self.value(obj, depth),
            MaybeRef::Ref(r) => {
                let id = r.into();
                let index = self.indices.entry(id).or_insert_with(|| {
                    self.queue.push(id);
                    self.queue.len()
                });
                Ok(Value::Ref(*index))
            }
        }
    }

    fn charge(&mut self, n: usize) -> Read<()> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > LIMIT { Err(UNSUPPORTED) } else { Ok(()) }
    }

    fn value(&mut self, obj: Object<'_>, depth: usize) -> Read<Value> {
        if depth > MAX_DEPTH {
            return Err(UNSUPPORTED);
        }
        Ok(match obj {
            Object::Null(_) => Value::Null,
            Object::Boolean(b) => Value::Bool(b),
            Object::Number(n) => Value::Number(n.as_f64()),
            Object::Name(n) => {
                self.charge(n.len())?;
                Value::Name(std::str::from_utf8(n.as_ref()).map_err(|_| UNSUPPORTED)?.into())
            }
            Object::String(s) => {
                self.charge(s.as_bytes().len())?;
                Value::Bytes(base64::encode(s.as_bytes()))
            }
            Object::Array(a) => {
                self.charge(a.data().len())?;
                Value::Array(items(&a).map(|v| self.item(v, depth + 1)).collect::<Read<_>>()?)
            }
            Object::Dict(d) => Value::Dict(self.entries(&d, depth, false)?),
            Object::Stream(s) => {
                let raw = s.raw_data();
                self.charge(raw.len())?;
                Value::Stream(self.entries(s.dict(), depth, true)?, base64::encode(&raw))
            }
        })
    }

    fn entries(&mut self, dict: &Dict<'_>, depth: usize, stream: bool) -> Read<Entries> {
        self.charge(dict.data().len())?;
        if dict.get::<Name<'_>>(b"Type").is_some_and(|t| matches!(t.as_ref(), b"Page" | b"Pages" | b"Catalog" | b"Filespec" | b"Sig")) {
            return Err(UNSUPPORTED);
        }
        let widget = is_widget(dict);
        let mut entries = Entries::new();
        for (name, value) in dict.entries() {
            let key = std::str::from_utf8(name.as_ref()).map_err(|_| UNSUPPORTED)?;
            if (widget && key == "P") || (stream && key == "Length") {
                continue;
            }
            check_key(key, widget)?;
            entries.insert(key.to_owned(), self.item(value, depth + 1)?);
        }
        Ok(entries)
    }
}

// Never transfer actions, scripts or attachments, including from a hand-edited native file.
fn check_key(key: &str, widget: bool) -> Read<()> {
    match key {
        // In an appearance state dictionary /A is just a name.
        "A" if widget => Err(UNSUPPORTED),
        "AA" | "JS" | "JavaScript" | "OpenAction" | "XFA" | "AF" | "EF" | "ByteRange" | "Pages" | "Annots" => Err(UNSUPPORTED),
        _ => Ok(()),
    }
}

/// Assign fresh object numbers above the writer's last object. A reference supplied by
/// a native document can only address a member of this form, never the writer's objects.
struct Numbers {
    first: u32,
    count: usize,
}

impl Numbers {
    fn id(&self, index: usize) -> Read<ObjRef> {
        if index >= self.count {
            return Err(UNSUPPORTED);
        }
        let n = self.first.checked_add(u32::try_from(index).map_err(|_| UNSUPPORTED)?).ok_or(UNSUPPORTED)?;
        Ok(ObjRef::new(n, 0))
    }

    fn object(&self, value: &Value, indirect: bool) -> Read<cos::Object> {
        use cos::Object as Out;
        Ok(match value {
            Value::Null => Out::Null,
            Value::Bool(b) => Out::Bool(*b),
            Value::Number(n) => Out::Real(*n),
            Value::Name(n) => Out::name(n),
            Value::Bytes(s) => Out::String(cos::PdfString::literal(base64::decode(s).ok_or(UNSUPPORTED)?)),
            Value::Array(a) => Out::Array(a.iter().map(|v| self.object(v, false)).collect::<Read<_>>()?),
            Value::Dict(d) => Out::Dict(self.dict(d)?),
            Value::Stream(..) if !indirect => return Err(UNSUPPORTED),
            Value::Stream(d, raw) => Out::Stream(cos::Stream::from_raw(self.dict(d)?, base64::decode(raw).ok_or(UNSUPPORTED)?)),
            Value::Ref(i) => Out::Ref(self.id(*i)?),
        })
    }

    fn dict(&self, entries: &Entries) -> Read<cos::Dict> {
        let mut dict = cos::Dict::new();
        let widget = matches!(entries.get("Subtype"), Some(Value::Name(n)) if n == "Widget");
        for (key, value) in entries {
            check_key(key, widget)?;
            dict.set(key.as_bytes(), self.object(value, false)?);
        }
        Ok(dict)
    }
}

pub(crate) fn prepare(doc: &Document, pages: &[(usize, crate::marks::PageBoxes)], standard: Standard) -> Result<Option<Form>, PdfError> {
    let Some(saved) = doc.unknown.get(KEY) else { return Ok(None) };
    if standard != Standard::None {
        return Err(PdfError::BadSetting("choose a regular PDF to keep interactive form fields".into()));
    }
    let form = Form::deserialize(saved).map_err(|_| PdfError::Write(UNSUPPORTED.into()))?;
    if pages.len() != form.pages.len()
        || pages.iter().zip(&form.pages).any(|((index, boxes), page)| {
            let r = boxes.media;
            doc.artboards[*index].id != page.board || r != boxes.trim || !same_size(r, page.size)
        })
    {
        return Err(PdfError::BadSetting(LAYOUT.into()));
    }
    Ok(Some(form))
}

impl Form {
    pub(crate) fn write(self, pdf: Vec<u8>, units: &[f64]) -> Result<Vec<u8>, PdfError> {
        if units.iter().any(|unit| *unit != 1.0) {
            return Err(PdfError::BadSetting(LAYOUT.into()));
        }
        let parsed = linearize::parse(&pdf).map_err(|e| PdfError::Write(e.into()))?;
        let patch = self.patch(&pdf, &parsed).map_err(|e| PdfError::Write(e.into()))?;
        patch.apply(&pdf, &parsed.xref)
    }

    fn patch(self, pdf: &[u8], parsed: &linearize::Parsed<'_>) -> Read<Patch> {
        if !matches!(self.objects.first(), Some(Value::Dict(d)) if d.contains_key("Fields")) {
            return Err(UNSUPPORTED);
        }
        let mut patch = Patch::new(&parsed.xref);
        let numbers = Numbers { first: u32::try_from(parsed.xref.count()).map_err(|_| UNSUPPORTED)?, count: self.objects.len() };
        let mut parents = HashMap::new();
        let (catalog, _) = parsed.xref.dict(pdf, parsed.root).ok_or(UNSUPPORTED)?;
        patch.replace(catalog, catalog, format!("/AcroForm {} ", numbers.id(0)?).into_bytes());
        for (&n, page) in parsed.pages.iter().zip(self.pages) {
            if page.widgets.is_empty() {
                continue;
            }
            let mut refs = String::new();
            for i in page.widgets {
                if parents.insert(i, n).is_some() {
                    return Err(UNSUPPORTED);
                }
                refs.push_str(&format!("{} ", numbers.id(i)?));
            }
            let (start, _) = parsed.xref.dict(pdf, n).ok_or(UNSUPPORTED)?;
            if let Some(at) = annotations_start(pdf, start)? {
                patch.replace(at, at, refs.into_bytes());
            } else {
                patch.replace(start, start, format!("/Annots [{refs}]").into_bytes());
            }
        }
        for (i, value) in self.objects.iter().enumerate() {
            let mut obj = numbers.object(value, true)?;
            if let Some(&n) = parents.get(&i) {
                let cos::Object::Dict(dict) = &mut obj else { return Err(UNSUPPORTED) };
                if dict.name(b"Subtype") != Some(b"Widget") {
                    return Err(UNSUPPORTED);
                }
                dict.set(b"P", ObjRef::new(n, 0));
            }
            let mut body = vec![];
            cos::serialize(&obj, &mut body);
            patch.add_object(body);
        }
        Ok(patch)
    }
}

/// The writer's own link annotations are an inline array. Skip whole page dictionary
/// values so that a nested key or a string cannot be mistaken for the page's /Annots.
fn annotations_start(pdf: &[u8], start: usize) -> Read<Option<usize>> {
    let mut lexer = Lexer::at(pdf, start);
    loop {
        match lexer.next().ok_or(UNSUPPORTED)?.0 {
            Tok::DictClose => return Ok(None),
            Tok::Name(b"Annots") => {
                let (Tok::ArrayOpen, _, at) = lexer.next().ok_or(UNSUPPORTED)? else { return Err(UNSUPPORTED) };
                return Ok(Some(at));
            }
            Tok::Name(_) => {
                lexer.object(0).ok_or(UNSUPPORTED)?;
            }
            _ => return Err(UNSUPPORTED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_patch_the_pages_own_inline_annotations() {
        let nested = b"/Resources << /Annots [] >> /Title (/Annots [) >>";
        assert_eq!(annotations_start(nested, 0), Ok(None));
        for malformed in [b"/Annots 7 0 R >>".as_slice(), b"[] >>"] {
            assert!(annotations_start(malformed, 0).is_err());
        }
    }

    #[test]
    fn a_resource_cannot_overflow_the_remaining_form_budget() {
        let mut graph = Graph::default();
        graph.charge(1).unwrap();
        assert!(graph.charge(usize::MAX).is_err());
    }
}
