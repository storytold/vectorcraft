//! The slices a Photoshop document (PSD or PSB) stores, for `document.open` and `file.place`
//! with `importSlices`: image resource 1050, read from the "Slices resource format" of Adobe's
//! public Photoshop File Formats Specification
//! (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>). Version 6 stores the slices
//! as records; versions 7 and 8 store them in a descriptor. The descriptor's keys, and the meaning
//! of the origin, type and background values, are read as the MIT-licensed ag-psd reads them
//! (<https://github.com/Agamnentzar/ag-psd>, `src/imageResources.ts` and `src/descriptor.ts`),
//! which agrees with psd.rb (<https://github.com/layervault/psd.rb>,
//! `lib/psd/resources/slices.rb`) on the keys both read.
//!
//! A slice the file marks as generated automatically is left out: the document lays out its own
//! auto slices around the others. A slice that follows a layer comes in as a user slice over the
//! rectangle the file stores for it. Each slice keeps its name, its type (Image or No Image), its
//! link, target, message, alternative text, cell text and background color; text alignment isn't
//! read. The file is untrusted: every read is checked, and the strings and the nesting and item count
//! of each slice's descriptor are capped. Desktop reads can continue into additional chunks when
//! free memory permits. The web app limits the file to one chunk.

use std::cell::Cell;

use craft_geom::Rect;
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::{SliceKind, SliceOptions};

use super::psdread::{Reader, TRUNCATED, resource};
use super::psdsource::PsdSource;

/// The image resource that holds the slices.
const SLICES: u16 = 1050;

/// The most slices one chunk of a file's slices has. Another chunk is read when there is memory for it
/// ([`Room`]).
const MAX_SLICES: usize = 10_000;

/// The deepest descriptor objects and lists nest.
const MAX_DEPTH: usize = 16;

/// The most values that are held at once: those of one slice's or comp's descriptor, or those beside the
/// list of them, nested ones included. In the web app, the most of the whole file.
const MAX_VALUES: usize = 200_000;

/// The error of descriptors that hold more than [`MAX_VALUES`].
const TOO_MANY_VALUES: &str = "the slices' descriptor holds too many values";

/// The most bytes read after version 6 records as descriptors that aren't any, for each part of the
/// resource of that size.
const MAX_MISREAD: u64 = 64 << 20;

/// The error of records that took more than [`MAX_MISREAD`].
const MISREAD: &str = "too much of the data after the slices isn't a descriptor";

/// The bytes of text that the items of one chunk past the first hold.
const CHUNK_TEXT: usize = 64 << 20;

/// Tracks room for the items of a list that is read a chunk at a time.
pub(super) struct Room {
    /// The most items of a chunk.
    most: usize,
    /// The bytes one item takes beside its texts.
    item: usize,
    /// The bytes of the texts taken since the memory was last asked for.
    text: Cell<usize>,
}

impl Room {
    /// Creates room for items of type `T` in chunks of up to `most` items.
    pub(super) fn new<T>(most: usize) -> Self {
        Self { most, item: size_of::<T>(), text: Cell::new(0) }
    }

    /// Checks room before decoding the item at `index`.
    pub(super) fn before(&self, index: usize, items: &str) -> Result<(), String> {
        if index < self.most {
            return Ok(());
        }
        if cfg!(target_family = "wasm") {
            return Err(format!("the file exceeds the web app limit of {} {items}", self.most));
        }
        if index.is_multiple_of(self.most) || self.text.get() >= CHUNK_TEXT {
            need_memory((self.most * self.item + CHUNK_TEXT) as u64).map_err(|e| e.to_string())?;
            self.text.set(0);
        }
        Ok(())
    }

    /// Counts the retained text bytes of a decoded item.
    pub(super) fn retain_text(&self, bytes: usize) {
        self.text.set(self.text.get().saturating_add(bytes));
    }
}

/// One slice as the file stores it.
#[derive(Clone, Debug, PartialEq)]
struct PsdSlice {
    /// Left, top, right and bottom, in the canvas's pixels.
    rect: [i64; 4],
    options: SliceOptions,
}

impl PsdSlice {
    /// Returns the number of bytes in the slice's retained strings.
    fn text_bytes(&self) -> usize {
        let o = &self.options;
        [&o.name, &o.url, &o.target, &o.message, &o.alt, &o.text, &o.background].map(|text| text.len()).iter().sum()
    }
}

/// The slices a file stores, those generated automatically left out, and its canvas.
struct Stored {
    slices: Vec<PsdSlice>,
    /// The canvas's width and height, in pixels.
    size: (u32, u32),
}

/// The slices `file` stores. `None` when it stores none (no `8BIM` resource 1050 before the image
/// resources end, or before a block that is cut short ahead of it). An error when it isn't a PSD or
/// PSB file, resource 1050 is cut short, or its slices can't be read.
fn read(file: &PsdSource<'_>) -> Result<Option<Stored>, String> {
    let h = file.header()?;
    let Some(data) = resource(&h.resources, SLICES)? else { return Ok(None) };
    Ok(Some(Stored { slices: decode(data)?, size: (h.width, h.height) }))
}

/// The slices of resource 1050's `data`.
fn decode(data: &[u8]) -> Result<Vec<PsdSlice>, String> {
    let mut r = Reader::new(data);
    match r.u32()? {
        6 => version_6(&mut r),
        7 | 8 => {
            if r.u32()? != 16 {
                return Err("the slices' descriptor has a version other than 16".into());
            }
            from_descriptor(&mut r)
        }
        v => Err(format!("the slices are stored in version {v}, which isn't read")),
    }
}

/// Version 6: the bounds of all the slices, the group's name, the count, then each slice's record.
fn version_6(r: &mut Reader<'_>) -> Result<Vec<PsdSlice>, String> {
    r.take(16)?;
    unicode(r)?;
    let count = r.u32()? as usize;
    if cfg!(target_family = "wasm") && count > MAX_SLICES {
        return Err(format!("the file has {count} slices, more than the {MAX_SLICES} read"));
    }
    let one_after_another = records_one_after_another(Reader::new(r.rest()), count)?;
    let mut after = After { values: MAX_VALUES, misread: Chunks::of(r.rest().len() as u64, MAX_MISREAD).most(MAX_MISREAD) };
    let (mut out, room) = (vec![], Room::new::<PsdSlice>(MAX_SLICES));
    for i in 0..count {
        cancel::check().map_err(|e| e.to_string())?;
        room.before(i, "slices")?;
        // The ID and group ID.
        r.take(8)?;
        let origin = r.u32()?;
        // A slice that follows a layer gives the layer's ID.
        if origin == 1 {
            r.take(4)?;
        }
        let name = unicode(r)?;
        let kind = if r.u32()? == 0 { SliceKind::NoImage } else { SliceKind::Image };
        let mut rect = [0i64; 4];
        for v in &mut rect {
            *v = i64::from(r.u32()? as i32);
        }
        let (url, target, message, alt) = (unicode(r)?, unicode(r)?, unicode(r)?, unicode(r)?);
        let html = r.u8()? != 0;
        let cell = unicode(r)?;
        // The horizontal and vertical alignment.
        r.take(8)?;
        let [a, red, green, blue] = r.array::<4>()?;
        let background = if a == 0 && red == 0 && green == 0 && blue == 0 {
            String::new()
        } else if a == 0 {
            "matte".into()
        } else {
            format!("#{red:02x}{green:02x}{blue:02x}")
        };
        // Photoshop 7 and later may follow a record with a descriptor (version 16); a record that
        // doesn't start one is the next slice. When the records follow one another, only the
        // last one may be followed by a descriptor.
        if (!one_after_another || i + 1 == count) && r.rest().starts_with(&16u32.to_be_bytes()) {
            after.read_past(r)?;
        }
        // Origin 0 is a slice generated automatically.
        let slice = (origin != 0).then(|| {
            let options = SliceOptions { kind, name, url, target, message, alt, text: cell_text(cell, html), background, ..Default::default() };
            PsdSlice { rect, options: for_kind(options) }
        });
        room.retain_text(slice.as_ref().map_or(0, PsdSlice::text_bytes));
        out.extend(slice);
    }
    Ok(out)
}

/// What reading the descriptors after version 6 records may still take.
struct After {
    /// The values of the descriptors: of each one, or of all of them in the web app.
    values: usize,
    /// The bytes of data that turns out not to be a descriptor, which is read again as the next slice.
    misread: u64,
}

impl After {
    /// Reads past the descriptor (version 16) at `r`. Data that isn't a descriptor is left for the next
    /// record. An error when it takes more than is left.
    fn read_past(&mut self, r: &mut Reader<'_>) -> Result<(), String> {
        let mut ahead = Reader::new(r.rest());
        ahead.u32()?;
        if !cfg!(target_family = "wasm") {
            self.values = MAX_VALUES;
        }
        let read = descriptor(&mut ahead, 0, &mut self.values);
        let used = r.rest().len() - ahead.rest().len();
        match read {
            Ok(_) => r.take(used).map(|_| ()),
            Err(e) if e == TOO_MANY_VALUES => Err(e),
            Err(_) => {
                self.misread = self.misread.checked_sub(used as u64).ok_or(MISREAD)?;
                Ok(())
            }
        }
    }
}

/// Checks whether the version 6 records are contiguous and followed by at most one descriptor.
/// Returns an error if the scan is canceled.
fn records_one_after_another(mut r: Reader<'_>, count: usize) -> Result<bool, String> {
    for _ in 0..count {
        cancel::check().map_err(|e| e.to_string())?;
        if skip_record(&mut r).is_err() {
            return Ok(false);
        }
    }
    let mut budget = MAX_VALUES;
    Ok(r.rest().is_empty() || (r.rest().starts_with(&16u32.to_be_bytes()) && r.u32().is_ok() && descriptor(&mut r, 0, &mut budget).is_ok()))
}

/// Reads past the version 6 record `r` starts with, in the layout [`version_6`] reads. Its strings
/// are checked and read past without being decoded.
fn skip_record(r: &mut Reader<'_>) -> Result<(), String> {
    // The ID and group ID.
    r.take(8)?;
    if r.u32()? == 1 {
        r.take(4)?;
    }
    units(r)?;
    // The type and the rectangle.
    r.take(20)?;
    for _ in 0..4 {
        units(r)?;
    }
    r.take(1)?;
    units(r)?;
    // The alignments and the background color.
    r.take(12)?;
    Ok(())
}

/// Reads slices from a version 7 or 8 resource descriptor.
fn from_descriptor(r: &mut Reader<'_>) -> Result<Vec<PsdSlice>, String> {
    let (mut out, room) = (vec![], Room::new::<PsdSlice>(MAX_SLICES));
    let listed = each_in_list(
        r,
        "slices",
        |i| room.before(i, "slices"),
        |slice| {
            let slice = from_value(&slice)?;
            room.retain_text(slice.as_ref().map_or(0, PsdSlice::text_bytes));
            out.extend(slice);
            Ok(())
        },
    )?;
    if listed { Ok(out) } else { Err("the slices' descriptor has no list of slices".into()) }
}

/// The slice that item `slice` of a descriptor's list is; `None` for one generated automatically.
fn from_value(slice: &Value) -> Result<Option<PsdSlice>, String> {
    let Value::Object(s) = slice else { return Err("the slices' descriptor lists something other than a slice".into()) };
    if matches!(field(s, "origin"), Some(Value::Enum(_, v)) if v == "autoGenerated") {
        return Ok(None);
    }
    let Some(Value::Object(b)) = field(s, "bounds") else { return Err("a slice in the slices' descriptor has no bounds".into()) };
    let edge = |k: &str| number(field(b, k)).ok_or_else(|| "a slice's bounds in the slices' descriptor aren't numbers".to_string());
    let rect = [edge("Left")?, edge("Top ")?, edge("Rght")?, edge("Btom")?];
    let text = |k: &str| match field(s, k) {
        Some(Value::Text(t)) => t.clone(),
        _ => String::new(),
    };
    let kind = if matches!(field(s, "Type"), Some(Value::Enum(_, v)) if v == "noImage") { SliceKind::NoImage } else { SliceKind::Image };
    let html = matches!(field(s, "cellTextIsHTML"), Some(Value::Bool(true)));
    let background = match field(s, "bgColorType") {
        Some(Value::Enum(_, v)) if v == "matte" => "matte".into(),
        Some(Value::Enum(_, v)) if v == "Clr " => match field(s, "bgColor") {
            Some(Value::Object(c)) => {
                let channel = |k: &str| number(field(c, k)).map(|v| v.clamp(0, 255));
                match (channel("Rd  "), channel("Grn "), channel("Bl  ")) {
                    (Some(r), Some(g), Some(b)) => format!("#{r:02x}{g:02x}{b:02x}"),
                    _ => String::new(),
                }
            }
            _ => String::new(),
        },
        _ => String::new(),
    };
    let options = SliceOptions {
        kind,
        name: text("Nm  "),
        url: text("url"),
        target: text("null"),
        message: text("Msge"),
        alt: text("altTag"),
        text: cell_text(text("cellText"), html),
        background,
        ..Default::default()
    };
    Ok(Some(PsdSlice { rect, options: for_kind(options) }))
}

/// `o` with only the options of its slice type: an Image slice's cell text isn't shown, and a No
/// Image slice has no link, target, message or alternative text.
fn for_kind(mut o: SliceOptions) -> SliceOptions {
    if o.kind == SliceKind::Image {
        o.text = String::new();
    } else {
        for s in [&mut o.url, &mut o.target, &mut o.message, &mut o.alt] {
            *s = String::new();
        }
    }
    o
}

/// A cell's text as the HTML a No Image slice shows: plain text has `&`, `<` and `>` escaped.
fn cell_text(text: String, html: bool) -> String {
    if html { text } else { text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
}

/// The longest text one string, key or class ID holds (UTF-16 units or bytes).
const MAX_TEXT: usize = 65_536;

/// An error unless `n`, the length a string or ID declares, is at most [`MAX_TEXT`].
fn text_len(n: usize) -> Result<usize, String> {
    if n > MAX_TEXT {
        return Err(format!("a text in the slices has more than the {MAX_TEXT} characters read"));
    }
    Ok(n)
}

/// A Unicode string: a count of UTF-16 units, then the units; trailing NULs dropped.
fn unicode(r: &mut Reader<'_>) -> Result<String, String> {
    let bytes = units(r)?;
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|u| u16::from_be_bytes(*u)).collect();
    Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

/// A Unicode string's units, as bytes: a count of UTF-16 units, then the units.
fn units<'a>(r: &mut Reader<'a>) -> Result<&'a [u8], String> {
    let n = text_len(r.u32()? as usize)?;
    r.take(n.checked_mul(2).ok_or(TRUNCATED)?)
}

/// A descriptor's value, as far as the slices and the layer comps ([`super::psdcomps`]) need it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Long(i32),
    Double(f64),
    Bool(bool),
    Text(String),
    /// An enumeration's type and value.
    Enum(String, String),
    Object(Vec<(String, Value)>),
    List(Vec<Value>),
    /// A value of another type, read past.
    Other,
}

/// The value with key `key`.
pub(super) fn field<'a>(d: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    d.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// A whole number: a long, or a finite double rounded.
pub(super) fn number(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Long(n) => Some(i64::from(*n)),
        Value::Double(d) if d.is_finite() && d.abs() < 1e12 => Some(d.round() as i64),
        _ => None,
    }
}

/// A key or class ID: a length, then that many characters, or four when the length is 0.
fn id(r: &mut Reader<'_>) -> Result<String, String> {
    let n = text_len(r.u32()? as usize)?;
    let b = r.take(if n == 0 { 4 } else { n })?;
    Ok(String::from_utf8_lossy(b).into_owned())
}

/// A class: its Unicode name, then its ID.
fn class(r: &mut Reader<'_>) -> Result<(), String> {
    unicode(r)?;
    id(r)?;
    Ok(())
}

/// A descriptor: its class, the count of its items, then each item's key, type and value.
fn descriptor(r: &mut Reader<'_>, depth: usize, budget: &mut usize) -> Result<Vec<(String, Value)>, String> {
    if depth > MAX_DEPTH {
        return Err("the slices' descriptor nests too deep".into());
    }
    class(r)?;
    let count = r.u32()? as usize;
    let mut out = vec![];
    for _ in 0..count {
        let key = id(r)?;
        let kind = r.array::<4>()?;
        out.push((key, value(r, &kind, depth, budget)?));
    }
    Ok(out)
}

/// Passes each item of the first list with the given key to `each`.
/// Calls `before` with the item's index before decoding it.
/// Returns `false` if the key is missing or its first value has another type.
/// Stops on cancellation, a descriptor error, or an error from either callback.
pub(super) fn each_in_list(
    r: &mut Reader<'_>,
    key: &str,
    mut before: impl FnMut(usize) -> Result<(), String>,
    mut each: impl FnMut(Value) -> Result<(), String>,
) -> Result<bool, String> {
    class(r)?;
    let mut listed = None;
    // The values beside the list; in the web app, those in it too.
    let mut budget = MAX_VALUES;
    for _ in 0..r.u32()? {
        let found = id(r)?;
        let kind = r.array::<4>()?;
        if listed.is_some() || found != key {
            value(r, &kind, 0, &mut budget)?;
            continue;
        }
        listed = Some(&kind == b"VlLs");
        if &kind != b"VlLs" {
            value(r, &kind, 0, &mut budget)?;
            continue;
        }
        if cfg!(target_family = "wasm") {
            budget = budget.checked_sub(1).ok_or(TOO_MANY_VALUES)?;
        }
        for i in 0..r.u32()? as usize {
            cancel::check().map_err(|e| e.to_string())?;
            before(i)?;
            let kind = r.array::<4>()?;
            let mut own = MAX_VALUES;
            let budget = if cfg!(target_family = "wasm") { &mut budget } else { &mut own };
            each(value(r, &kind, 1, budget)?)?;
        }
    }
    Ok(listed == Some(true))
}

/// A value of type `kind`.
fn value(r: &mut Reader<'_>, kind: &[u8; 4], depth: usize, budget: &mut usize) -> Result<Value, String> {
    *budget = budget.checked_sub(1).ok_or(TOO_MANY_VALUES)?;
    Ok(match kind {
        b"long" => Value::Long(r.u32()? as i32),
        b"doub" => Value::Double(f64::from_be_bytes(r.array()?)),
        b"UntF" => {
            r.take(4)?;
            Value::Double(f64::from_be_bytes(r.array()?))
        }
        b"UnFl" => {
            r.take(4)?;
            Value::Double(f64::from(f32::from_be_bytes(r.array()?)))
        }
        b"bool" => Value::Bool(r.u8()? != 0),
        b"TEXT" => Value::Text(unicode(r)?),
        b"enum" => Value::Enum(id(r)?, id(r)?),
        b"Objc" | b"GlbO" => Value::Object(descriptor(r, depth + 1, budget)?),
        b"VlLs" => {
            if depth >= MAX_DEPTH {
                return Err("the slices' descriptor nests too deep".into());
            }
            let count = r.u32()? as usize;
            let mut items = vec![];
            for _ in 0..count {
                let kind = r.array::<4>()?;
                items.push(value(r, &kind, depth + 1, budget)?);
            }
            Value::List(items)
        }
        b"comp" => {
            r.take(8)?;
            Value::Other
        }
        b"type" | b"GlbC" => {
            class(r)?;
            Value::Other
        }
        b"tdta" | b"alis" => {
            let n = r.u32()? as usize;
            r.take(n)?;
            Value::Other
        }
        b"obj " => {
            let count = r.u32()? as usize;
            for _ in 0..count {
                *budget = budget.checked_sub(1).ok_or(TOO_MANY_VALUES)?;
                match &r.array::<4>()? {
                    b"prop" => {
                        class(r)?;
                        id(r)?;
                    }
                    b"Clss" => class(r)?,
                    b"Enmr" => {
                        class(r)?;
                        id(r)?;
                        id(r)?;
                    }
                    b"rele" => {
                        class(r)?;
                        r.take(4)?;
                    }
                    b"Idnt" | b"indx" => {
                        r.take(4)?;
                    }
                    b"name" => {
                        class(r)?;
                        unicode(r)?;
                    }
                    k => return Err(format!("the slices' descriptor has a reference of an unknown kind ({})", String::from_utf8_lossy(k))),
                }
            }
            Value::Other
        }
        k => return Err(format!("the slices' descriptor has a value of an unknown type ({})", String::from_utf8_lossy(k))),
    })
}

type LaidSlices = (Vec<(Rect, SliceOptions)>, Vec<String>);

/// Returns the PSD or PSB file's slices clipped to `canvas` in points, along with any warnings.
/// Returns an error if the read is canceled.
pub fn over<'a>(file: impl Into<PsdSource<'a>>, canvas: Rect) -> Result<LaidSlices, cancel::Cancelled> {
    match read(&file.into()) {
        Ok(None) => Ok((vec![], vec![])),
        Ok(Some(s)) => Ok(laid_over(s.slices, s.size, canvas)),
        Err(e) if e == cancel::Cancelled.to_string() => Err(cancel::Cancelled),
        Err(e) => Ok((vec![], vec![format!("the slices can't be read ({e}) and were left out")])),
    }
}

/// `slices` of a canvas of `size` pixels laid over `canvas` (points).
fn laid_over(slices: Vec<PsdSlice>, (w, h): (u32, u32), canvas: Rect) -> (Vec<(Rect, SliceOptions)>, Vec<String>) {
    let (sx, sy) = (canvas.width() / f64::from(w.max(1)), canvas.height() / f64::from(h.max(1)));
    let mut out = vec![];
    let stored = slices.len();
    for s in slices {
        let [l, t, r, b] = s.rect;
        let (l, r) = (l.clamp(0, i64::from(w)), r.clamp(0, i64::from(w)));
        let (t, b) = (t.clamp(0, i64::from(h)), b.clamp(0, i64::from(h)));
        if l < r && t < b {
            let x = |v: i64| canvas.x0 + v as f64 * sx;
            let y = |v: i64| canvas.y0 + v as f64 * sy;
            out.push((Rect::new(x(l), y(t), x(r), y(b)), s.options));
        }
    }
    let warnings = match stored - out.len() {
        0 => vec![],
        1 => vec!["1 slice lies outside the canvas or has no size and was left out".to_string()],
        n => vec![format!("{n} slices lie outside the canvas or have no size and were left out")],
    };
    (out, warnings)
}

/// Counts the slices that come in. Returns zero for missing or unreadable slices.
/// Returns an error if the read is canceled.
pub(crate) fn count(file: &PsdSource<'_>) -> Result<usize, String> {
    match read(file) {
        Ok(Some(Stored { slices, size: (w, h) })) => Ok(laid_over(slices, (w, h), Rect::new(0.0, 0.0, f64::from(w), f64::from(h))).0.len()),
        Err(e) if e == cancel::Cancelled.to_string() => Err(e),
        _ => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::SPARE_MEMORY;
    use vectorcraft_doc::source::with_free;

    use super::*;

    /// A descriptor without a name, of class `null`, holding `items`: each a key and a type with its
    /// value.
    fn holding(items: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = [&[0; 8][..], b"null", &(items.len() as u32).to_be_bytes()].concat();
        for (key, value) in items {
            b.extend([&[0; 4][..], key.as_bytes(), value].concat());
        }
        b
    }

    /// Checks the item and text limits before decoding the next item.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn another_chunk_needs_memory_for_its_items_and_their_texts() {
        let needed = SPARE_MEMORY + 80 + CHUNK_TEXT as u64;
        let take = |index, text, free| {
            let room = Room::new::<u64>(10);
            room.retain_text(text);
            with_free(Some(free), None, || room.before(index, "items").is_ok())
        };
        assert_eq!([needed - 1, needed].map(|free| take(10, 0, free)), [false, true], "the second chunk's first item");
        assert_eq!([needed - 1, needed].map(|free| take(11, CHUNK_TEXT, free)), [false, true], "its text is used up");
        assert!(take(9, CHUNK_TEXT, 0), "the first chunk");
        assert!(take(11, CHUNK_TEXT - 1, 0), "within the second chunk");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_descriptor_item_is_checked_before_it_is_decoded() {
        let data = holding(&[("list", b"VlLs\0\0\0\x02long\0\0\0\x01????")]);
        let read = |free| {
            let room = Room::new::<u64>(1);
            with_free(Some(free), None, || each_in_list(&mut Reader::new(&data), "list", |i| room.before(i, "items"), |_| Ok(())))
        };
        assert_eq!(read(0), Err(vectorcraft_doc::source::SourceError::Memory.to_string()));
        assert!(read(u64::MAX).unwrap_err().contains("unknown type"));
    }

    /// Rejects a streamed descriptor item whose nested values exceed its budget.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_streamed_descriptor_item_has_its_own_value_limit() {
        let mut list = [b"VlLs\0\0\0\x01VlLs".as_slice(), &(MAX_VALUES as u32).to_be_bytes()].concat();
        list.extend(b"bool\x01".repeat(MAX_VALUES));
        let data = holding(&[("list", &list)]);
        let read = each_in_list(&mut Reader::new(&data), "list", |_| Ok(()), |_| Ok(()));
        assert_eq!(read, Err(TOO_MANY_VALUES.into()));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_version_6_record_is_checked_before_it_is_decoded() {
        let mut data = [&[0; 20][..], &((MAX_SLICES + 1) as u32).to_be_bytes()].concat();
        data.resize(data.len() + 69 * MAX_SLICES, 0);
        let read = |free| with_free(Some(free), None, || version_6(&mut Reader::new(&data)));
        assert_eq!(read(0), Err(vectorcraft_doc::source::SourceError::Memory.to_string()));
        assert_eq!(read(u64::MAX), Err(TRUNCATED.to_string()));
    }

    /// Data after a record that turns out not to be a descriptor is left where it is, and takes what was
    /// read of it from the bytes allowed for that.
    #[test]
    fn data_that_is_no_descriptor_is_read_only_so_often() {
        let data = [&16u32.to_be_bytes()[..], &holding(&[("item", b"????")])].concat();
        let mut after = After { values: MAX_VALUES, misread: data.len() as u64 };
        let mut r = Reader::new(&data);
        assert_eq!(after.read_past(&mut r), Ok(()));
        assert_eq!((after.misread, r.rest().len()), (0, data.len()));
        assert_eq!(after.read_past(&mut r), Err(MISREAD.to_string()));
    }

    /// Canceling during a descriptor list stops before the next item.
    #[test]
    fn cancellation_stops_between_descriptor_list_items() {
        let data = holding(&[("list", b"VlLs\0\0\0\x02long\0\0\0\x01long\0\0\0\x02")]);
        let token = CancelToken::new();
        let mut items = vec![];
        let listed = scope(&token, None, || {
            each_in_list(
                &mut Reader::new(&data),
                "list",
                |_| Ok(()),
                |item| {
                    items.push(item);
                    token.cancel();
                    Ok(())
                },
            )
        });
        assert_eq!(listed, Err(Cancelled.to_string()));
        assert_eq!(items, [Value::Long(1)]);
    }

    /// Canceling the version 6 layout scan stops before reading the next record.
    #[test]
    fn a_canceled_version_6_layout_scan_returns_cancellation() {
        let token = CancelToken::new();
        token.cancel();
        let scanned = scope(&token, None, || records_one_after_another(Reader::new(&[]), 1));
        assert_eq!(scanned, Err(Cancelled.to_string()));
    }

    /// The web app rejects an oversized version 6 count before reading records.
    #[cfg(target_family = "wasm")]
    #[test]
    fn the_web_app_checks_the_version_6_count_up_front() {
        let count = MAX_SLICES + 1;
        let data = [&[0; 20][..], &(count as u32).to_be_bytes()].concat();
        let result = with_free(Some(u64::MAX), None, || version_6(&mut Reader::new(&data)));
        assert_eq!(result, Err(format!("the file has {count} slices, more than the {MAX_SLICES} read")));
    }

    /// The first value with the key is the list. A later one with that key is read past, and a first one
    /// of another type leaves the descriptor without the list.
    #[test]
    fn a_descriptor_gives_the_items_of_the_first_value_with_the_key() {
        let list = |n: u8| [&b"VlLs\0\0\0\x01long\0\0\0"[..], &[n]].concat();
        let read = |items: &[(&str, &[u8])]| {
            let (data, mut got) = (holding(items), vec![]);
            let listed = each_in_list(
                &mut Reader::new(&data),
                "list",
                |_| Ok(()),
                |item| {
                    got.push(item);
                    Ok(())
                },
            );
            (listed, got)
        };
        assert_eq!(read(&[("else", &list(1)), ("list", &list(2)), ("list", &list(3))]), (Ok(true), vec![Value::Long(2)]));
        assert_eq!(read(&[("list", b"bool\x01"), ("list", &list(3))]), (Ok(false), vec![]));
    }
}
