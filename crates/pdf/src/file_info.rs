//! File › File Info read from a PDF (and a PDF-compatible `.ai`): the document information
//! dictionary (ISO 32000-1 §14.3.3) and the XMP packet of the catalog's metadata stream (§14.3.2,
//! ISO 16684-1). Where both give a field, the XMP packet's value is taken; a packet that can't be
//! read leaves the information dictionary's values.
//!
//! File › File Info's metadata templates are XMP packets of the same properties: [`metadata_template`]
//! writes one and [`read_template`] reads one back. JPEG, TIFF, WebP and PSD exports store the same
//! packet.

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{DateTime, Dict, Stream};
use craft_xml::{Canonical, Doctype, El, Limits, Names, Options};

use crate::import_scan::text_string;

/// The longest XMP packet read, in bytes once decoded; a longer one is left out.
const MAX_XMP: usize = 8 << 20;
/// The deepest the elements of an XMP packet may nest; a packet nested deeper is left out.
const MAX_NESTING: usize = 256;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/"; // brand-ok: the XMP namespace the files use
pub(crate) const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/"; // brand-ok: the XMP namespace the files use
const PDF: &str = "http://ns.adobe.com/pdf/1.3/"; // brand-ok: the XMP namespace the files use
const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/"; // brand-ok: the XMP namespace the files use
const X: &str = "adobe:ns:meta/"; // brand-ok: the XMP namespace the files use
/// The namespace in which a PDF/A file names its part of the standard (ISO 19005).
const PDF_A_ID: &str = "http://www.aiim.org/pdfa/ns/id/";

/// The longest metadata template [`read_template`] reads, in bytes.
pub const MAX_TEMPLATE_BYTES: usize = MAX_XMP;

const XMP_NAMESPACES: Canonical<'static> = Canonical::new(&[
    ("rdf", RDF),
    ("dc", DC),
    ("xmp", XMP),
    ("xmpRights", XMP_RIGHTS),
    ("pdf", PDF),
    ("pdfaid", PDF_A_ID),
    ("photoshop", PHOTOSHOP), // brand-ok: the XMP namespace prefix the files use
]);

/// The File Info fields a PDF gives, each `None` when the file gives none (or only blank text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileInfo {
    /// XMP `dc:title` (its `x-default` item, else its first), else Info `Title`.
    pub title: Option<String>,
    /// XMP `dc:creator` (its names joined with ", "), else Info `Author`.
    pub author: Option<String>,
    /// XMP `photoshop:AuthorsPosition`.
    pub author_title: Option<String>,
    /// XMP `dc:description` (its `x-default` item, else its first), else Info `Subject`.
    pub description: Option<String>,
    /// XMP `dc:subject`, else XMP `pdf:Keywords` or Info `Keywords` split at commas and semicolons.
    pub keywords: Option<Vec<String>>,
    /// XMP `xmp:Rating`, a whole number from 0 to 5 (a rejected file's -1 and other values are
    /// left out).
    pub rating: Option<u8>,
    /// XMP `dc:rights` (its `x-default` item, else its first).
    pub copyright_notice: Option<String>,
    /// XMP `xmpRights:WebStatement`.
    pub copyright_url: Option<String>,
    /// XMP `xmpRights:Marked`: true for a copyrighted work, false for a public-domain one.
    pub copyrighted: Option<bool>,
    /// XMP `xmp:CreateDate`, else Info `CreationDate`, as Unix seconds (UTC).
    pub created: Option<i64>,
    /// XMP `xmp:ModifyDate`, else Info `ModDate`, as Unix seconds (UTC).
    pub modified: Option<i64>,
}

/// The File Info of `bytes` (a PDF, or a PDF-compatible `.ai`), opened with `password` when it is
/// encrypted; `None` when it can't be opened.
pub fn file_info(bytes: &[u8], password: Option<&str>) -> Option<FileInfo> {
    Some(file_info_in(&crate::pages::open(bytes, password).ok()?))
}

/// [`file_info`] of a parsed PDF.
pub(crate) fn file_info_in(pdf: &Pdf) -> FileInfo {
    let mut f = packet(pdf).and_then(|p| xmp(&p)).unwrap_or_default();
    let info = pdf.metadata();
    let text = |b: &Option<Vec<u8>>| b.as_deref().map(text_string).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    f.title = f.title.or_else(|| text(&info.title));
    f.author = f.author.or_else(|| text(&info.author));
    f.description = f.description.or_else(|| text(&info.subject));
    f.keywords = f.keywords.or_else(|| text(&info.keywords).map(|k| split(&k)).filter(|k| !k.is_empty()));
    f.created = f.created.or_else(|| info.creation_date.and_then(pdf_date));
    f.modified = f.modified.or_else(|| info.modification_date.and_then(pdf_date));
    f
}

/// The names of this app in the Producer of the PDF files it wrote: its present one and its first one.
const PRODUCERS: [&str; 2] = [crate::APP, "DrawCraft"];

/// Whether this app wrote `pdf`: the information dictionary names it as the Producer or, in a file
/// that gives none there (PDF 2.0), the XMP packet does in a description of the file itself
/// ([`descriptions`]).
pub(crate) fn written_here(pdf: &Pdf) -> bool {
    match &pdf.metadata().producer {
        Some(name) => PRODUCERS.contains(&text_string(name).as_str()),
        None => packet(pdf).as_deref().and_then(parse).and_then(|root| producer(&root)).is_some_and(|name| PRODUCERS.contains(&name.as_str())),
    }
}

/// Whether `pdf` says that it is a PDF/A file: its XMP packet names a part of the standard, a whole number from
/// 1 on, in a description of the file itself.
pub(crate) fn is_pdf_a(pdf: &Pdf) -> bool {
    let is_part = |part: &String| part.parse::<u32>().is_ok_and(|part| part > 0);
    let root = packet(pdf).as_deref().and_then(parse);
    root.as_ref().and_then(top_rdf).is_some_and(|rdf| property(&descriptions(rdf), "pdfaid:part").iter().any(is_part))
}

/// The `pdf:Producer` of the file itself in the packet `root`, in its [`top_rdf`]: the first that is not
/// blank. This app writes it as plain text, so a URI, a list, a structure or a value with a qualifier (an
/// element inside it, or an attribute other than a namespace declaration) is not one.
fn producer(root: &El) -> Option<String> {
    let plain = |p: &&El| p.elements().next().is_none() && p.attrs.len() == p.ns_decls().count();
    descriptions(top_rdf(root)?).into_iter().find_map(|d| {
        let elements = d.children("pdf:Producer").filter(plain).map(|p| p.text().into_owned());
        let attribute = d.attr("pdf:Producer").map(str::to_string);
        attribute.into_iter().chain(elements).map(|name| name.trim().to_string()).find(|name| !name.is_empty())
    })
}

/// The catalog's metadata stream, decoded; `None` past [`MAX_XMP`] bytes.
fn packet(pdf: &Pdf) -> Option<Vec<u8>> {
    let xref = pdf.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id())?;
    let data = catalog.get::<Stream<'_>>(b"Metadata")?.decoded_within(MAX_XMP + 1).ok()?;
    (data.len() <= MAX_XMP).then(|| data.into_owned())
}

/// The File Info fields of the XMP packet `packet`; `None` when it can't be read ([`parse`]).
fn xmp(packet: &[u8]) -> Option<FileInfo> {
    read_xmp(packet, false)
}

/// The File Info fields of the metadata template `bytes`, an XMP packet as [`metadata_template`]
/// writes one (or any XMP file); `None` when it is longer than [`MAX_TEMPLATE_BYTES`], isn't XML in
/// UTF-8 or UTF-16, has a document type declaration or no `rdf:RDF` element, or nests more than [`MAX_NESTING`] deep.
pub fn read_template(bytes: &[u8]) -> Option<FileInfo> {
    if bytes.len() > MAX_TEMPLATE_BYTES {
        return None;
    }
    read_xmp(bytes, true)
}

/// The root element of the XMP packet `packet`, its names with the prefixes of [`XMP_NAMESPACES`]
/// whatever prefixes the packet binds; `None` when it isn't XML in UTF-8 or UTF-16, has a document type
/// declaration, or nests more than [`MAX_NESTING`] deep.
fn parse(packet: &[u8]) -> Option<El> {
    let text = xml_text(packet)?;
    let opts = Options {
        names: Names::Canonical(&XMP_NAMESPACES),
        doctype: Doctype::Reject,
        limits: Limits { max_depth: MAX_NESTING, ..Limits::DEFAULT },
        ..Options::default()
    }
    .strict();
    opts.parse(text.as_bytes()).ok()
}

/// The packet's `rdf:RDF` element where XMP has it: `root` or its child.
fn top_rdf(root: &El) -> Option<&El> {
    std::iter::once(root).chain(root.elements()).find(|n| n.is("rdf:RDF"))
}

/// The `rdf:RDF` element File Info is read from: [`top_rdf`], else the first at any depth.
fn rdf(root: &El) -> Option<&El> {
    top_rdf(root).or_else(|| root.find("rdf:RDF"))
}

/// The descriptions of the file itself, right under `rdf`: those with an empty `rdf:about`
/// or none. Where there are none of these, the file's name is the first `rdf:about`, as a packet describes
/// one resource (ISO 16684-1, 7.4). Those with another name, or with an `rdf:ID` or `rdf:nodeID` in place of
/// it, are of other resources and left out. Old packets write these attributes without the prefix.
fn descriptions(rdf: &El) -> Vec<&El> {
    let mut found: Vec<(&str, &El)> = vec![];
    for d in rdf.children("rdf:Description") {
        let node = ["rdf:ID", "rdf:nodeID"].iter().any(|name| d.attr_or_plain(name).is_some());
        match d.attr_or_plain("rdf:about") {
            None if node => {}
            name => found.push((name.unwrap_or_default(), d)),
        }
    }
    let first = found.first().map_or("", |(name, _)| *name);
    let file = if found.iter().any(|(name, _)| name.is_empty()) { "" } else { first };
    found.into_iter().filter(|(name, _)| *name == file).map(|(_, d)| d).collect()
}

/// [`xmp`]; with `need_rdf`, `None` for XML that has no `rdf:RDF` element.
fn read_xmp(packet: &[u8], need_rdf: bool) -> Option<FileInfo> {
    let root = parse(packet)?;
    let rdf = rdf(&root);
    if need_rdf && rdf.is_none() {
        return None;
    }
    let descriptions = rdf.map(descriptions).unwrap_or_default();
    let get = |name: &str| property(&descriptions, name);
    let first = |name: &str| get(name).into_iter().next();
    let creators = get("dc:creator");
    let subjects = get("dc:subject");
    Some(FileInfo {
        title: first("dc:title"),
        author: (!creators.is_empty()).then(|| creators.join(", ")),
        author_title: first("photoshop:AuthorsPosition"), // brand-ok: the XMP property name the files use
        description: first("dc:description"),
        keywords: if subjects.is_empty() { first("pdf:Keywords").map(|k| split(&k)).filter(|k| !k.is_empty()) } else { Some(subjects) },
        rating: first("xmp:Rating").and_then(|r| rating(&r)),
        copyright_notice: first("dc:rights"),
        copyright_url: first("xmpRights:WebStatement"),
        copyrighted: first("xmpRights:Marked").and_then(|m| match m.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }),
        created: first("xmp:CreateDate").and_then(|d| xmp_date(&d)),
        modified: first("xmp:ModifyDate").and_then(|d| xmp_date(&d)),
    })
}

/// An `xmp:Rating` value as File Info takes one: a whole number from 0 to 5, written as an integer
/// or as a real with no fraction (`3`, `3.0`). The rejected rating -1, fractions and other values
/// give `None`.
fn rating(s: &str) -> Option<u8> {
    let r: f64 = s.trim().parse().ok()?;
    (r.fract() == 0.0 && (0.0..=5.0).contains(&r)).then_some(r as u8)
}

/// The metadata template of `f`: an XMP packet (ISO 16684-1) holding its title (`dc:title`), author
/// (`dc:creator`), author title (`photoshop:AuthorsPosition`), description (`dc:description`),
/// keywords (`dc:subject`), rating (`xmp:Rating`), copyright status (`xmpRights:Marked`), notice
/// (`dc:rights`) and URL (`xmpRights:WebStatement`), each where `f` gives it, which
/// [`read_template`] reads back. The dates are left out.
pub fn metadata_template(f: &FileInfo) -> String {
    use crate::post::xml_text as esc;
    let alt = |name: &str, v: &str| format!("   <{name}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></{name}>\n", esc(v));
    let simple = |name: &str, v: &str| format!("   <{name}>{}</{name}>\n", esc(v));
    let blank = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let mut props = String::new();
    if let Some(v) = blank(&f.title) {
        props.push_str(&alt("dc:title", &v));
    }
    if let Some(v) = blank(&f.author) {
        props.push_str(&format!("   <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>\n", esc(&v)));
    }
    if let Some(v) = blank(&f.author_title) {
        props.push_str(&simple("photoshop:AuthorsPosition", &v)); // brand-ok: the XMP property name the files use
    }
    if let Some(v) = blank(&f.description) {
        props.push_str(&alt("dc:description", &v));
    }
    let keywords: Vec<&str> = f.keywords.iter().flatten().map(|k| k.trim()).filter(|k| !k.is_empty()).collect();
    if !keywords.is_empty() {
        let items: String = keywords.iter().map(|k| format!("<rdf:li>{}</rdf:li>", esc(k))).collect();
        props.push_str(&format!("   <dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject>\n"));
    }
    if let Some(r) = f.rating {
        props.push_str(&simple("xmp:Rating", &r.to_string()));
    }
    if let Some(c) = f.copyrighted {
        props.push_str(&simple("xmpRights:Marked", if c { "True" } else { "False" }));
    }
    if let Some(v) = blank(&f.copyright_notice) {
        props.push_str(&alt("dc:rights", &v));
    }
    if let Some(v) = blank(&f.copyright_url) {
        props.push_str(&simple("xmpRights:WebStatement", &v));
    }
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"{X}\">\n <rdf:RDF xmlns:rdf=\"{RDF}\">\n  <rdf:Description rdf:about=\"\" xmlns:dc=\"{DC}\" xmlns:xmp=\"{XMP}\" xmlns:xmpRights=\"{XMP_RIGHTS}\" xmlns:photoshop=\"{PHOTOSHOP}\">\n{props}  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n" // brand-ok: the XMP namespace prefix the files use
    )
}

/// A packet's text: UTF-8 (with or without a byte order mark), or UTF-16 told by its byte order
/// mark or by a zero byte beside the `<` it starts with.
fn xml_text(b: &[u8]) -> Option<String> {
    let utf16 = |be: bool| {
        let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| if be { u16::from_be_bytes(*c) } else { u16::from_le_bytes(*c) }).collect();
        String::from_utf16(&units).ok().map(|s| s.trim_start_matches('\u{FEFF}').to_string())
    };
    match b {
        [0xFE, 0xFF, ..] | [0, b'<', ..] => utf16(true),
        [0xFF, 0xFE, ..] | [b'<', 0, ..] => utf16(false),
        _ => std::str::from_utf8(b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)).ok().map(str::to_string),
    }
}

/// The values of property `name` on the first of `descriptions` that gives it: an attribute
/// of the `rdf:Description`, or a property element's items ([`items`]), blank ones left out.
fn property(descriptions: &[&El], name: &str) -> Vec<String> {
    for d in descriptions {
        if let Some(v) = d.attr(name).map(str::trim).filter(|v| !v.is_empty()) {
            return vec![v.to_string()];
        }
        let found = d.children(name).map(items).find(|v| !v.is_empty());
        if let Some(v) = found {
            return v;
        }
    }
    vec![]
}

/// The items of property element `p`: the `rdf:li` of its `rdf:Seq`, `rdf:Bag` or `rdf:Alt` (the
/// `x-default` language item first), else its own value ([`value_of`]); trimmed, blank ones left
/// out.
fn items(p: &El) -> Vec<String> {
    let array = p.elements().find(|c| matches!(c.name.as_str(), "rdf:Seq" | "rdf:Bag" | "rdf:Alt"));
    let mut values: Vec<(bool, String)> = match array {
        Some(a) => a.children("rdf:li").map(|li| (li.attr("xml:lang").is_some_and(|l| l.eq_ignore_ascii_case("x-default")), value_of(li))).collect(),
        None => vec![(false, value_of(p))],
    };
    // A stable sort: the `x-default` item first, the others in their order.
    values.sort_by_key(|(default, _)| !default);
    values.into_iter().map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty()).collect()
}

/// The value of element `n`: the URI of its `rdf:resource` attribute (how RDF writes a URI value);
/// for a qualified value, its `rdf:value` (an attribute or an element, on `n` or on an
/// `rdf:Description` inside it), without the qualifiers; else the text inside it.
fn value_of(mut n: &El) -> String {
    // Each step goes to an element inside `n`, so the loop ends.
    loop {
        if let Some(uri) = n.attr("rdf:resource") {
            return uri.to_string();
        }
        let holder = n.child("rdf:Description").unwrap_or(n);
        if let Some(v) = holder.attr("rdf:value") {
            return v.to_string();
        }
        match holder.child("rdf:value") {
            Some(v) => n = v,
            None => return n.deep_text(),
        }
    }
}

/// Keywords written as one text (Info `Keywords`, XMP `pdf:Keywords`): split at commas and
/// semicolons, trimmed, blank ones left out.
fn split(s: &str) -> Vec<String> {
    s.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()).map(str::to_string).collect()
}

/// A PDF date (Info `CreationDate`, `ModDate`) as Unix seconds; `None` for a day its month doesn't
/// have.
fn pdf_date(d: DateTime) -> Option<i64> {
    let sign = if d.utc_offset_hour < 0 { -1 } else { 1 };
    let offset = i64::from(d.utc_offset_hour) * 60 + sign * i64::from(d.utc_offset_minute);
    let [year, month, day] = [d.year, d.month.into(), d.day.into()].map(i64::from);
    let time = [d.hour, d.minute, d.second].map(i64::from);
    in_month(year, month, day).then(|| unix([year, month, day, time[0], time[1], time[2]], offset))
}

/// Whether `day` is a day of `month` (1 to 12) in `year` (proleptic Gregorian).
fn in_month(year: i64, month: i64, day: i64) -> bool {
    let ymd = i32::try_from(year).ok().zip(u32::try_from(month).ok()).zip(u32::try_from(day).ok());
    ymd.is_some_and(|((y, m), d)| chrono::NaiveDate::from_ymd_opt(y, m, d).is_some())
}

/// An XMP date (ISO 16684-1: `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, then optionally `Thh:mm`, `:ss` with
/// a fraction, and a zone `Z` or `±hh:mm`) as Unix seconds; `None` when it isn't one.
fn xmp_date(s: &str) -> Option<i64> {
    let num = |p: Option<&str>, len: usize, max: i64| -> Option<i64> {
        let p = p?;
        let n: i64 = p.parse().ok().filter(|_| p.len() == len && p.bytes().all(|b| b.is_ascii_digit()))?;
        (n <= max).then_some(n)
    };
    let (date, time) = s.trim().split_once('T').map_or((s.trim(), None), |(d, t)| (d, Some(t)));
    let mut ymd = date.split('-');
    let year = num(ymd.next(), 4, 9999)?;
    let month = ymd.next().map_or(Some(1), |m| num(Some(m), 2, 12).filter(|m| *m >= 1))?;
    let day = ymd.next().map_or(Some(1), |d| num(Some(d), 2, 31).filter(|d| *d >= 1))?;
    if ymd.next().is_some() || !in_month(year, month, day) {
        return None;
    }
    let Some(time) = time else { return Some(unix([year, month, day, 0, 0, 0], 0)) };
    let (clock, zone) = time.find(['Z', '+', '-']).map_or((time, ""), |at| time.split_at(at));
    let mut hms = clock.split(':');
    let hour = num(hms.next(), 2, 23)?;
    let minute = num(hms.next(), 2, 59)?;
    // A leap second (60) counts as 59; the fraction is dropped.
    let second = hms.next().map_or(Some(0), |s| num(s.split('.').next(), 2, 60).map(|s| s.min(59)))?;
    if hms.next().is_some() {
        return None;
    }
    let offset = match zone {
        "" | "Z" => 0,
        _ => {
            let (sign, hm) = zone.split_at_checked(1)?;
            let (h, m) = hm.split_once(':')?;
            (if sign == "-" { -1 } else { 1 }) * (num(Some(h), 2, 23)? * 60 + num(Some(m), 2, 59)?)
        }
    };
    Some(unix([year, month, day, hour, minute, second], offset))
}

/// `[year, month, day, hour, minute, second]` at a UTC offset of `offset` minutes → Unix seconds
/// (the inverse of [`vectorcraft_doc::metadata::civil`]). The date has already passed [`in_month`],
/// so it is a real day; an impossible one reads as the epoch rather than panicking.
fn unix([year, month, day, hour, minute, second]: [i64; 6], offset: i64) -> i64 {
    let days = i32::try_from(year)
        .ok()
        .zip(u32::try_from(month).ok())
        .zip(u32::try_from(day).ok())
        .and_then(|((y, m), d)| chrono::NaiveDate::from_ymd_opt(y, m, d))
        .zip(chrono::NaiveDate::from_ymd_opt(1970, 1, 1))
        .map(|(date, epoch)| (date - epoch).num_days())
        .unwrap_or(0);
    days * 86_400 + hour * 3600 + minute * 60 + second - offset * 60
}
