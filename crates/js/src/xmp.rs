//! XMP metadata for the scripts' `XMPMeta` and `XMPFile` ([`crate::xmp_classes`]): a packet read
//! into the list of its top-level properties and written back as RDF/XML, as the XMP Specification
//! Part 1 (ISO 16684-1,
//! <https://raw.githubusercontent.com/adobe/XMP-Toolkit-SDK/main/docs/XMPSpecificationPart1.pdf>)
//! describes the serialization.
//!
//! A packet is read with `craft_xml`, which refuses a document type declaration and every entity
//! reference other than the predefined and numeric ones, and bounds the input, the nesting, the
//! nodes and the attributes. The `rdf:Description` elements under `rdf:RDF` give the properties:
//! a simple value (text, or a URI in `rdf:resource`), an array of simple items (`rdf:Bag`,
//! `rdf:Seq` or `rdf:Alt`, each item with an optional `xml:lang`), or any other value (a structure,
//! a value with qualifiers, an array of structures), which is kept as the XML it was written in,
//! without the blank text between its elements ([`write_rest`]), and
//! written back with the namespace declarations it uses; a value with qualifiers in the `rdf:value`
//! form gives the text and the options of its `rdf:value`. [`tree`] reads and changes the parts of a
//! value, [`path`] names them, [`alias`] holds the names that stand for a property in another
//! place, [`date`] reads and writes the text of a date, and [`mod@write`] writes a packet. The
//! namespaces of the property, element and attribute names under `rdf:Description` are added to the
//! realm's [`Registry`] with the prefix the packet gives them, or a new prefix when that one is taken;
//! a namespace the packet declares and no such name uses is not added.
//!
//! VectorCraft's own rules: a packet or a written packet holds at most [`MAX_BYTES`] bytes and
//! 1,048,576 elements and stretches of text, elements nest at most 64 deep, and each holds at most 1,024 attributes and has at most 1,024
//! namespace declarations in scope, both as read and as written; a
//! child of `rdf:RDF` other than `rdf:Description` and text beside the descriptions or their
//! properties make the packet malformed, and a property given twice keeps its first value.
//! Explicit `rdf:about` values must agree, including empty values. Qualified names have valid prefix and local parts;
//! only spaces, tabs, carriage returns and line feeds count as indentation.
//! [`find_packet`] finds only a UTF-8 packet. A realm registers at most [`MAX_NAMESPACES`] namespaces holding at most
//! [`MAX_REGISTRY_BYTES`] bytes, each URI at most [`MAX_URI_BYTES`] bytes and each prefix at most
//! [`MAX_PREFIX_BYTES`] bytes. A packet that declares a longer prefix is refused.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_xml::{Doctype, El, Limits, Names, Node, Options, UnknownEntity, XML_NS};

pub(crate) mod alias;
pub(crate) mod date;
pub(crate) mod list;
pub(crate) mod merge;
pub(crate) mod path;
pub(crate) mod tree;
pub(crate) mod walk;
pub(crate) mod write;

pub(crate) use path::Step;

#[cfg(test)]
thread_local! {
    pub(crate) static ACCOUNTING_ITEM_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static ITEM_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The bytes added to the packets being written.
    pub(crate) static PACKET_BYTES_WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The RDF namespace.
pub(crate) const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// The namespace of the `x:xmpmeta` element around a packet's `rdf:RDF`.
const X: &str = "adobe:ns:meta/"; // brand-ok: the XMP namespace the files use
/// The Dublin Core namespace.
pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
/// The XMP basic namespace.
pub(crate) const XMP: &str = "http://ns.adobe.com/xap/1.0/"; // brand-ok: the XMP namespace the files use
/// The XMP rights namespace.
pub(crate) const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/"; // brand-ok: the XMP namespace the files use
/// The PDF namespace.
pub(crate) const PDF: &str = "http://ns.adobe.com/pdf/1.3/"; // brand-ok: the XMP namespace the files use
/// The namespace of the image editor's properties.
pub(crate) const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/"; // brand-ok: the XMP namespace the files use
/// The XML namespace.
pub(crate) const XML: &str = XML_NS;
/// The namespace of the `xmlns` attributes, which no prefix may name.
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

/// The most bytes of a packet read or written.
pub const MAX_BYTES: usize = 8 << 20;
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 1 << 20;
const MAX_ATTRS: usize = 1024;
/// The most namespaces a realm registers.
const MAX_NAMESPACES: usize = 4096;
/// The most bytes of a namespace URI a realm registers.
pub(crate) const MAX_URI_BYTES: usize = 1024;
/// The most bytes of a namespace prefix a realm registers, a `_n_` suffix included.
pub(crate) const MAX_PREFIX_BYTES: usize = 128;
/// The most bytes a realm's namespaces hold, counted by [`Registry::bytes`].
pub(crate) const MAX_REGISTRY_BYTES: usize = 1 << 20;
/// The bytes counted for each namespace besides its URI and prefix.
const ENTRY_BYTES: usize = 96;
/// The bytes counted for comparing a prefix with one namespace binding.
pub(crate) const BINDING_BYTES: u64 = 32;
/// The bytes counted for making a prefix and looking it up.
const TRY_BYTES: u64 = 1024;
/// The `id` of a packet wrapper (XMP Specification Part 1, 7.3.2).
const WRAPPER_ID: &str = "W5M0MpCehiHzreSzNTczkc9d";
/// The most bytes [`find_packet`] reads of a packet header, from its `<?xpacket begin=` to its
/// `?>`.
const MAX_HEADER: usize = 256;

/// The property is a URI (`rdf:resource`).
pub(crate) const PROP_VALUE_IS_URI: u32 = 0x2;
/// The property has qualifiers.
const PROP_HAS_QUALIFIERS: u32 = 0x10;
/// The property is a qualifier.
const PROP_IS_QUALIFIER: u32 = 0x20;
/// The property has an `xml:lang` qualifier.
pub(crate) const PROP_HAS_LANG: u32 = 0x40;
/// The property is a structure.
pub(crate) const PROP_IS_STRUCT: u32 = 0x100;
/// The property is an array.
pub(crate) const PROP_IS_ARRAY: u32 = 0x200;
/// The array's order matters (`rdf:Seq`).
pub(crate) const ARRAY_IS_ORDERED: u32 = 0x400;
/// The array's items are alternatives (`rdf:Alt`).
pub(crate) const ARRAY_IS_ALTERNATIVE: u32 = 0x800;
/// The array's items are text in several languages.
pub(crate) const ARRAY_IS_ALTTEXT: u32 = 0x1000;

/// Why XMP could not be read, written or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum XmpError {
    /// The packet is not well-formed XML, or not XMP.
    Malformed,
    /// The packet, or the packet written, is longer than [`MAX_BYTES`], or a namespace URI is longer
    /// than [`MAX_URI_BYTES`] or its prefix longer than [`MAX_PREFIX_BYTES`].
    TooLarge,
    /// The realm already has [`MAX_NAMESPACES`] namespaces, or one more would take its namespaces
    /// over [`MAX_REGISTRY_BYTES`].
    Namespaces,
    /// A name that is not an XML name without a colon, or a prefix that names another namespace.
    BadName,
    /// Text with a character XML does not allow.
    BadText,
    /// An unsupported packet language, or a path into a value whose parts are not reached.
    NotYet,
    /// Metadata that uses a namespace the realm has no prefix for, which deleting it leaves.
    NoPrefix,
    /// The metadata a packet gives is larger than the budget [`parse_within`] was given.
    Heap,
    /// The packet takes this many bytes without padding, more than [`write::Padding::Fill`] allows.
    Length(usize),
}

/// The kind of an array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Form {
    Bag,
    Seq,
    Alt,
}

impl Form {
    fn element(self) -> &'static str {
        match self {
            Form::Bag => "rdf:Bag",
            Form::Seq => "rdf:Seq",
            Form::Alt => "rdf:Alt",
        }
    }

    /// The array's options, as `XMPProperty.options` gives them.
    fn options(self) -> u32 {
        match self {
            Form::Bag => PROP_IS_ARRAY,
            Form::Seq => PROP_IS_ARRAY | ARRAY_IS_ORDERED,
            Form::Alt => PROP_IS_ARRAY | ARRAY_IS_ORDERED | ARRAY_IS_ALTERNATIVE,
        }
    }

    /// The form the options of a new array give: `Alt` with [`ARRAY_IS_ALTERNATIVE`] or
    /// [`ARRAY_IS_ALTTEXT`], `Seq` with [`ARRAY_IS_ORDERED`], else `Bag`.
    pub(crate) fn from_options(options: u32) -> Form {
        if options & (ARRAY_IS_ALTERNATIVE | ARRAY_IS_ALTTEXT) != 0 {
            Form::Alt
        } else if options & ARRAY_IS_ORDERED != 0 {
            Form::Seq
        } else {
            Form::Bag
        }
    }
}

/// An item of an array of simple values.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) text: String,
    pub(crate) lang: Option<String>,
}

impl Clone for Item {
    fn clone(&self) -> Self {
        #[cfg(test)]
        ITEM_COPIES.with(|copies| copies.set(copies.get() + 1));
        Self { text: self.text.clone(), lang: self.lang.clone() }
    }
}

impl Item {
    /// Does the item name a language? `xml:lang=""` names none.
    pub(crate) fn has_lang(&self) -> bool {
        self.lang.as_deref().is_some_and(|l| !l.is_empty())
    }

    /// The options `XMPProperty.options` gives for the item: an `xml:lang` qualifier, also an empty
    /// one, is a qualifier and a language, as on a property.
    pub(crate) fn options(&self) -> u32 {
        if self.lang.is_some() { PROP_HAS_QUALIFIERS | PROP_HAS_LANG } else { 0 }
    }
}

/// A property's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Simple {
        text: String,
        uri: bool,
    },
    Array {
        form: Form,
        items: Vec<Item>,
    },
    /// A value kept as the XML element it was read as, without the blank text between its elements
    /// and with the namespace declarations it uses, its options and its text when it has one.
    Other {
        xml: String,
        /// Validation counts the expanded XML without retaining it.
        expanded_bytes: usize,
        options: u32,
        text: Option<String>,
        /// The most namespace declarations `xml` puts in scope at one of its elements.
        decls: usize,
    },
}

impl Value {
    /// The options `XMPProperty.options` gives.
    pub(crate) fn options(&self) -> u32 {
        match self {
            Value::Simple { uri, .. } => {
                if *uri {
                    PROP_VALUE_IS_URI
                } else {
                    0
                }
            }
            Value::Array { form, items } => {
                let alt_text = *form == Form::Alt && !items.is_empty() && items.iter().all(Item::has_lang);
                form.options() | if alt_text { ARRAY_IS_ALTTEXT } else { 0 }
            }
            Value::Other { options, .. } => *options,
        }
    }

    /// The text `XMPProperty.value` gives; `None` for an array or a structure.
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Value::Simple { text, .. } => Some(text),
            Value::Array { .. } => None,
            Value::Other { text, .. } => text.as_deref(),
        }
    }
}

/// A top-level property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Prop {
    /// The namespace, which the properties a packet gives in the same namespace share.
    pub(crate) ns: Rc<str>,
    pub(crate) name: String,
    pub(crate) value: Value,
}

impl Prop {
    /// The estimated bytes the property holds.
    pub(crate) fn heap_bytes(&self) -> usize {
        let value = match &self.value {
            Value::Simple { text, .. } => text.len(),
            Value::Array { items, .. } => {
                #[cfg(test)]
                ACCOUNTING_ITEM_VISITS.with(|visits| visits.set(visits.get() + items.len()));
                items.iter().map(|i| 48 + i.text.len() + i.lang.as_ref().map_or(0, String::len)).sum()
            }
            Value::Other { expanded_bytes, text, .. } => expanded_bytes + text.as_ref().map_or(0, String::len),
        };
        96 + self.ns.len() + self.name.len() + value
    }
}

/// The metadata of one `XMPMeta`: its `rdf:about` and its properties, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Meta {
    pub(crate) about: String,
    pub(crate) props: Vec<Prop>,
}

impl Meta {
    /// The estimated bytes the metadata holds.
    pub(crate) fn heap_bytes(&self) -> usize {
        32 + self.about.len() + self.props.iter().map(Prop::heap_bytes).sum::<usize>()
    }

    /// The position of the property `name` in the namespace `ns`.
    pub(crate) fn find(&self, ns: &str, name: &str) -> Option<usize> {
        self.props.iter().position(|p| &*p.ns == ns && p.name == name)
    }
}

/// The namespaces a realm knows, each with its prefix (without the colon), in the order they were
/// registered.
#[derive(Clone, Debug)]
pub(crate) struct Registry {
    /// Prefix by namespace, and namespace by prefix: each namespace has one prefix and each prefix
    /// names one namespace.
    prefixes: HashMap<String, String>,
    uris: HashMap<String, String>,
    /// The bytes the namespaces hold, as [`entry_bytes`] counts them.
    bytes: usize,
    /// The bytes compared since [`Registry::take_work`] was last called.
    work: u64,
    /// The bytes of work after which a packet is no longer read ([`Registry::limit_work`]).
    most_work: u64,
    /// How many namespaces were taken out.
    removals: u64,
}

/// The bytes counted for the namespace `uri` with the prefix `prefix`: both strings are kept twice.
fn entry_bytes(uri: &str, prefix: &str) -> usize {
    ENTRY_BYTES + 2 * (uri.len() + prefix.len())
}

/// The namespaces every realm knows, with their prefixes.
const STANDARD: [(&str, &str); 8] =
    [("rdf", RDF), ("x", X), ("xml", XML), ("dc", DC), ("xmp", XMP), ("xmpRights", XMP_RIGHTS), ("pdf", PDF), ("photoshop", PHOTOSHOP)]; // brand-ok: the XMP namespace prefix the files use

impl Default for Registry {
    fn default() -> Self {
        Self {
            prefixes: STANDARD.iter().map(|(p, u)| ((*u).to_string(), (*p).to_string())).collect(),
            uris: STANDARD.iter().map(|(p, u)| ((*p).to_string(), (*u).to_string())).collect(),
            bytes: STANDARD.iter().map(|(p, u)| entry_bytes(u, p)).sum(),
            work: 0,
            most_work: u64::MAX,
            removals: 0,
        }
    }
}

impl Registry {
    /// The bytes compared since the last call to find free prefixes and, in the packets read, the
    /// namespaces of names. A registration or a packet that was refused counts too. Ends the limit
    /// [`Registry::limit_work`] set.
    pub(crate) fn take_work(&mut self) -> u64 {
        self.most_work = u64::MAX;
        std::mem::take(&mut self.work)
    }

    /// Lets the next packet be read until the namespaces of its names take more than `bytes` of
    /// work. What a read past that gives has no meaning: [`Registry::take_work`] is over `bytes`.
    pub(crate) fn limit_work(&mut self, bytes: u64) {
        self.most_work = bytes;
    }

    /// The bytes the namespaces hold, at most [`MAX_REGISTRY_BYTES`].
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The prefix of the namespace `uri`.
    pub(crate) fn prefix_of(&self, uri: &str) -> Option<&str> {
        self.prefixes.get(uri).map(String::as_str)
    }

    /// The namespace the prefix `prefix` names.
    pub(crate) fn uri_of(&self, prefix: &str) -> Option<&str> {
        self.uris.get(prefix).map(String::as_str)
    }

    /// Registers the namespace `uri` with the prefix `suggested` (a trailing colon is left out), or
    /// with `suggested_1_`, `suggested_2_` … when that one names another namespace. → the prefix
    /// the namespace has, which is its earlier one when it was registered before. A URI over
    /// [`MAX_URI_BYTES`] or a prefix over [`MAX_PREFIX_BYTES`] is [`XmpError::TooLarge`], and a
    /// namespace past [`MAX_NAMESPACES`] or [`MAX_REGISTRY_BYTES`] is [`XmpError::Namespaces`].
    pub(crate) fn register(&mut self, uri: &str, suggested: &str) -> Result<String, XmpError> {
        let (prefix, growth) = self.registration(uri, suggested)?;
        self.add(uri, &prefix, growth);
        Ok(prefix)
    }

    /// Adds the namespace `uri` with the prefix and the bytes [`Registry::registration`] gave for it.
    pub(crate) fn add(&mut self, uri: &str, prefix: &str, growth: usize) {
        if growth != 0 {
            self.bytes += growth;
            self.prefixes.insert(uri.to_string(), prefix.to_string());
            self.uris.insert(prefix.to_string(), uri.to_string());
        }
    }

    /// The prefix and retained bytes a registration would add, without adding the namespace. The
    /// prefixes it tries are counted for [`Registry::take_work`], and it stops with an error when
    /// they take more than [`Registry::limit_work`] allows.
    pub(crate) fn registration(&mut self, uri: &str, suggested: &str) -> Result<(String, usize), XmpError> {
        if let Some(p) = self.prefix_of(uri) {
            return Ok((p.to_string(), 0));
        }
        let suggested = suggested.strip_suffix(':').unwrap_or(suggested);
        if uri.len() > MAX_URI_BYTES || suggested.len() > MAX_PREFIX_BYTES {
            return Err(XmpError::TooLarge);
        }
        // XML does not allow the prefix `xmlns` to be declared or a prefix to name its namespace.
        if uri.is_empty() || !is_text(uri) || !is_ncname(suggested) || suggested == "xmlns" || uri == XMLNS {
            return Err(XmpError::BadName);
        }
        if self.prefixes.len() >= MAX_NAMESPACES {
            return Err(XmpError::Namespaces);
        }
        let mut prefix = suggested.to_string();
        let mut n = 0usize;
        loop {
            self.work = self.work.saturating_add(TRY_BYTES);
            if self.work > self.most_work {
                return Err(XmpError::Namespaces);
            }
            if self.uri_of(&prefix).is_none() {
                break;
            }
            n += 1;
            prefix = format!("{suggested}_{n}_");
        }
        if prefix.len() > MAX_PREFIX_BYTES {
            return Err(XmpError::TooLarge);
        }
        let bytes = self.bytes.saturating_add(entry_bytes(uri, &prefix));
        if bytes > MAX_REGISTRY_BYTES {
            return Err(XmpError::Namespaces);
        }
        let growth = entry_bytes(uri, &prefix);
        Ok((prefix, growth))
    }

    /// Takes out the namespace `uri`, which must not be [`Registry::is_built_in`], and gives the
    /// bytes it held.
    pub(crate) fn remove(&mut self, uri: &str) -> usize {
        let Some(prefix) = self.prefixes.remove(uri) else { return 0 };
        self.uris.remove(&prefix);
        let freed = entry_bytes(uri, &prefix);
        self.bytes -= freed;
        self.removals += 1;
        freed
    }

    /// How many namespaces [`Registry::remove`] took out. A namespace keeps its prefix while this stays
    /// the same.
    pub(crate) fn removals(&self) -> u64 {
        self.removals
    }

    /// Is `uri` one of the namespaces every realm knows? The packets written use some of them.
    pub(crate) fn is_built_in(uri: &str) -> bool {
        STANDARD.iter().any(|(_, standard)| *standard == uri)
    }

    /// One line for each namespace, in the order of the prefixes: `prefix: => uri`.
    pub(crate) fn dump(&self) -> String {
        let mut lines: Vec<String> = self.uris.iter().map(|(prefix, uri)| format!("{prefix}: => {uri}\n")).collect();
        lines.sort_unstable();
        lines.concat()
    }
}

/// Is `s` an XML name without a colon?
pub(crate) fn is_ncname(s: &str) -> bool {
    craft_xml::is_name(s) && !s.contains(':')
}

/// Does `s` hold only characters XML allows?
pub(crate) fn is_text(s: &str) -> bool {
    s.chars().all(craft_xml::is_xml_char)
}

/// The order of a language alternative's items: `x-default` first, the others by language without
/// regard to case.
fn lang_key(lang: Option<&str>) -> (bool, String) {
    let lang = lang.unwrap_or("").to_ascii_lowercase();
    (lang != "x-default", lang)
}

/// The text of a packet's bytes in UTF-8 or UTF-16, without its byte order mark. UTF-16 without a
/// mark is known by the zero byte beside the first character, which is `<` or a space.
pub(crate) fn text_of_bytes(bytes: &[u8]) -> Result<String, XmpError> {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, rest) = bytes.as_chunks::<2>();
        if !rest.is_empty() {
            return Err(XmpError::Malformed);
        }
        char::decode_utf16(pairs.iter().map(|pair| unit(*pair))).collect::<Result<String, _>>().map_err(|_| XmpError::Malformed)
    };
    let text = match bytes {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0, 1..=0xFF, ..] => utf16(bytes, u16::from_be_bytes)?,
        [1..=0xFF, 0, ..] => utf16(bytes, u16::from_le_bytes)?,
        [0xEF, 0xBB, 0xBF, rest @ ..] => std::str::from_utf8(rest).map_err(|_| XmpError::Malformed)?.to_string(),
        _ => std::str::from_utf8(bytes).map_err(|_| XmpError::Malformed)?.to_string(),
    };
    if text.len() > MAX_BYTES { Err(XmpError::TooLarge) } else { Ok(text) }
}

/// The bindings of namespace prefixes in scope, innermost last; `""` is the default namespace.
struct Scope {
    bindings: Vec<(String, String)>,
    /// The bindings [`lookup`] went through and the prefixes [`collect_prefixes`] did.
    compared: Cell<u64>,
    /// How many of them there may be; no name has a namespace after that.
    most: u64,
}

impl Scope {
    fn new() -> Scope {
        Scope { bindings: Vec::new(), compared: Cell::new(0), most: u64::MAX }
    }

    /// Counts `n` more comparisons. → whether they are within the most there may be.
    fn compare(&self, n: usize) -> bool {
        self.compared.set(self.compared.get().saturating_add(n as u64));
        self.compared.get() <= self.most
    }

    fn len(&self) -> usize {
        self.bindings.len()
    }

    fn truncate(&mut self, len: usize) {
        self.bindings.truncate(len);
    }
}

fn push_decls(el: &El, scope: &mut Scope) {
    for (prefix, uri) in el.ns_decls() {
        scope.bindings.push((prefix.to_string(), uri.to_string()));
    }
}

/// Is `name` a namespace declaration?
fn is_decl(name: &str) -> bool {
    name == "xmlns" || name.starts_with("xmlns:")
}

fn valid_qualified_name(name: &str) -> bool {
    name.split_once(':').map_or_else(|| is_ncname(name), |(prefix, local)| is_ncname(prefix) && is_ncname(local))
}

fn valid_packet_names(element: &El) -> bool {
    valid_qualified_name(&element.name)
        && element.attrs.iter().all(|(name, _)| valid_qualified_name(name))
        && element.elements().all(valid_packet_names)
}

/// Is each prefix that `el` and the elements inside it declare at most [`MAX_PREFIX_BYTES`] long?
/// [`BINDING_BYTES`] pays for comparing a prefix of that length.
fn short_prefixes(el: &El) -> bool {
    el.ns_decls().all(|(prefix, _)| prefix.len() <= MAX_PREFIX_BYTES) && el.elements().all(short_prefixes)
}

/// The namespace and local name of the qualified name `name`: an unprefixed element is in the
/// default namespace, an unprefixed attribute (`element` false) in none. `None` for a prefix
/// nothing declares.
fn resolve<'n>(name: &'n str, scope: &Scope, element: bool) -> Option<(String, &'n str)> {
    lookup(name, scope, element).map(|(ns, local)| (ns.to_string(), local))
}

/// [`resolve`] without a copy of the namespace, whose length only the declaration limits.
fn lookup<'s, 'n>(name: &'n str, scope: &'s Scope, element: bool) -> Option<(&'s str, &'n str)> {
    if let Some((prefix, local)) = name.split_once(':') {
        if !is_ncname(prefix) || !is_ncname(local) {
            return None;
        }
    } else if !is_ncname(name) {
        return None;
    }
    let (prefix, local) = match name.split_once(':') {
        Some((p, l)) => (p, l),
        None if element => ("", name),
        None => return Some(("", name)),
    };
    if prefix == "xml" {
        return Some((XML, local));
    }
    if !scope.compare(scope.len()) {
        return None;
    }
    match scope.bindings.iter().rev().find(|(p, _)| p == prefix) {
        Some((_, uri)) => Some((uri, local)),
        None if prefix.is_empty() => Some(("", local)),
        None => None,
    }
}

fn is_named(name: &str, scope: &Scope, element: bool, ns: &str, local: &str) -> bool {
    lookup(name, scope, element).is_some_and(|(u, l)| u == ns && l == local)
}

/// The text of `el`'s own text and CDATA children.
fn text_of(el: &El) -> String {
    let mut s = String::new();
    for n in &el.children {
        if let Node::Text(t) | Node::CData(t) = n {
            s.push_str(t);
        }
    }
    s
}

/// The attributes of `el` that are not namespace declarations.
fn attrs(el: &El) -> Vec<(&str, &str)> {
    el.attrs.iter().filter(|(k, _)| !is_decl(k)).map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// The `rdf:RDF` element at or below `el`, with `scope` holding the bindings in scope there.
fn find_rdf<'a>(el: &'a El, scope: &mut Scope, language: Option<&'a str>) -> Option<(&'a El, Option<&'a str>)> {
    let mark = scope.len();
    push_decls(el, scope);
    let language = inherited_language(el, scope, language);
    if is_named(&el.name, scope, true, RDF, "RDF") {
        return Some((el, language));
    }
    for c in el.elements() {
        if let Some(found) = find_rdf(c, scope, language) {
            return Some(found);
        }
    }
    scope.truncate(mark);
    None
}

fn inherited_language<'a>(el: &'a El, scope: &Scope, language: Option<&'a str>) -> Option<&'a str> {
    attrs(el).into_iter().find(|(name, _)| is_named(name, scope, false, XML, "lang")).map(|(_, value)| value).or(language)
}

/// Tests: reads the packet `text` with no budget ([`parse_within`]).
#[cfg(test)]
pub(crate) fn parse(text: &str, registry: &mut Registry) -> Result<Meta, XmpError> {
    parse_within(text, registry, usize::MAX)
}

/// Reads the packet `text`, registering the namespaces it uses in `registry`, and stops with
/// [`XmpError::Heap`] as soon as the properties read hold more than `budget` bytes, as
/// [`Meta::heap_bytes`] counts them. A packet that fails to read leaves the namespaces of `registry`
/// unchanged and still adds to its [`Registry::take_work`].
pub(crate) fn parse_within(text: &str, registry: &mut Registry, budget: usize) -> Result<Meta, XmpError> {
    parse_staged(text, registry, budget, true)
}

/// Checks a packet within `budget` without retaining expanded XML fragments.
pub(crate) fn validate_within(text: &str, registry: &mut Registry, budget: usize) -> Result<(), XmpError> {
    parse_staged(text, registry, budget, false).map(|_| ())
}

fn parse_staged(text: &str, registry: &mut Registry, budget: usize, retain_fragments: bool) -> Result<Meta, XmpError> {
    let mut staged = registry.clone();
    let mut scope = Scope { most: registry.most_work / BINDING_BYTES, ..Scope::new() };
    let read = parse_into(text, &mut staged, &mut scope, budget, retain_fragments);
    staged.work = staged.work.saturating_add(scope.compared.get().saturating_mul(BINDING_BYTES));
    registry.work = staged.work;
    if read.is_ok() {
        *registry = staged;
    }
    read
}

/// The properties a packet has given so far.
struct Reading {
    meta: Meta,
    /// The names `meta` has.
    seen: HashSet<(Rc<str>, String)>,
    /// The namespaces of the properties, each held once.
    pool: HashSet<Rc<str>>,
    /// The bytes `meta` holds, and the most it may hold.
    bytes: usize,
    budget: usize,
    retain_fragments: bool,
}

impl Reading {
    /// The shared copy of the namespace `ns`.
    fn intern(&mut self, ns: String) -> Rc<str> {
        if let Some(shared) = self.pool.get(ns.as_str()) {
            return Rc::clone(shared);
        }
        let shared: Rc<str> = ns.into();
        self.pool.insert(Rc::clone(&shared));
        shared
    }

    /// Adds `prop` unless a property of that name was read before.
    fn add(&mut self, prop: Prop) -> Result<(), XmpError> {
        if self.seen.insert((Rc::clone(&prop.ns), prop.name.clone())) {
            self.bytes = self.bytes.saturating_add(prop.heap_bytes());
            if self.bytes > self.budget {
                return Err(XmpError::Heap);
            }
            self.meta.props.push(prop);
        }
        Ok(())
    }
}

/// Is `node` text that is not XML whitespace alone?
fn is_stray_text(node: &Node) -> bool {
    matches!(node, Node::Text(t) | Node::CData(t) if !t.trim_matches([' ', '\t', '\r', '\n']).is_empty())
}

/// Reads the packet `text`, with `scope` empty at the start.
fn parse_into(text: &str, registry: &mut Registry, scope: &mut Scope, budget: usize, retain_fragments: bool) -> Result<Meta, XmpError> {
    if text.len() > MAX_BYTES {
        return Err(XmpError::TooLarge);
    }
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let limits = Limits { max_input: MAX_BYTES, max_depth: MAX_DEPTH, max_nodes: MAX_NODES, max_attrs: MAX_ATTRS, ..Limits::DEFAULT };
    let opts = Options {
        names: Names::AsWritten,
        doctype: Doctype::Reject,
        unknown_entity: UnknownEntity::Error,
        drop_blank_text: false,
        limits,
        ..Options::default()
    }
    .strict();
    let root = opts.parse(text.as_bytes()).map_err(|e| if e.is_limit() { XmpError::TooLarge } else { XmpError::Malformed })?;
    if !valid_packet_names(&root) {
        return Err(XmpError::Malformed);
    }
    if !short_prefixes(&root) {
        return Err(XmpError::TooLarge);
    }
    let (rdf, language) = find_rdf(&root, scope, None).ok_or(XmpError::Malformed)?;
    let mut explicit_subject = None;
    // Text beside the descriptions or their properties is not RDF.
    if rdf.children.iter().any(is_stray_text) {
        return Err(XmpError::Malformed);
    }
    let mut reading = Reading { meta: Meta::default(), seen: HashSet::new(), pool: HashSet::new(), bytes: 32, budget, retain_fragments };
    for d in rdf.elements() {
        let mark = scope.len();
        push_decls(d, scope);
        if !is_named(&d.name, scope, true, RDF, "Description") || d.children.iter().any(is_stray_text) {
            return Err(XmpError::Malformed);
        }
        if inherited_language(d, scope, language).is_some_and(|language| !language.is_empty()) {
            return Err(XmpError::NotYet);
        }
        for (k, v) in attrs(d) {
            let Some((ns, local)) = resolve(k, scope, false) else { return Err(XmpError::Malformed) };
            if ns == RDF {
                if local == "about" {
                    if explicit_subject.is_some_and(|subject| subject != v) {
                        return Err(XmpError::Malformed);
                    }
                    explicit_subject = Some(v);
                }
                if local == "about" && reading.meta.about.is_empty() {
                    reading.meta.about = v.to_string();
                    reading.bytes = reading.bytes.saturating_add(v.len());
                    if reading.bytes > reading.budget {
                        return Err(XmpError::Heap);
                    }
                }
                continue;
            }
            if ns.is_empty() || ns == XML {
                continue;
            }
            let prefix = k.split_once(':').map_or("ns", |(p, _)| p);
            registry.register(&ns, prefix)?;
            let ns = reading.intern(ns);
            reading.add(Prop { ns, name: local.to_string(), value: Value::Simple { text: v.to_string(), uri: false } })?;
        }
        for p in d.elements() {
            let prop = read_property(p, scope, registry, &mut reading)?;
            reading.add(prop)?;
        }
        scope.truncate(mark);
    }
    Ok(reading.meta)
}

fn read_property(p: &El, scope: &mut Scope, registry: &mut Registry, reading: &mut Reading) -> Result<Prop, XmpError> {
    let mark = scope.len();
    push_decls(p, scope);
    let (ns, local) = resolve(&p.name, scope, true).ok_or(XmpError::Malformed)?;
    if ns.is_empty() || ns == RDF || ns == XML {
        return Err(XmpError::Malformed);
    }
    let prefix = p.name.split_once(':').map_or("ns", |(p, _)| p);
    registry.register(&ns, prefix)?;
    let ns = reading.intern(ns);
    let duplicate = reading.seen.contains(&(Rc::clone(&ns), local.to_string()));
    let own = attrs(p);
    let children: Vec<&El> = p.elements().collect();
    let value = if children.is_empty() && own.is_empty() {
        Value::Simple { text: text_of(p), uri: false }
    } else if let ([], [(k, v)]) = (children.as_slice(), own.as_slice())
        && is_named(k, scope, false, RDF, "resource")
        && text_of(p).trim_matches([' ', '\t', '\r', '\n']).is_empty()
    {
        Value::Simple { text: (*v).to_string(), uri: true }
    } else if let (Some(array), true) = (array_of(&children, scope), own.is_empty() && text_of(p).trim_matches([' ', '\t', '\r', '\n']).is_empty()) {
        array
    } else {
        // A written packet puts a property 3 elements deep (`x:xmpmeta`, `rdf:RDF`,
        // `rdf:Description`), which may be deeper than the packet read put it.
        if PROPERTY_DEPTH + height(p) > MAX_DEPTH {
            return Err(XmpError::TooLarge);
        }
        register_names(p, scope, registry)?;
        register_nested(p, scope, registry)?;
        let available = if duplicate { usize::MAX } else { reading.budget.saturating_sub(reading.bytes).saturating_sub(96 + ns.len() + local.len()) };
        other(p, &own, &children, scope, mark, (available, reading.retain_fragments && !duplicate))?
    };
    scope.truncate(mark);
    Ok(Prop { ns, name: local.to_string(), value })
}

/// Registers the namespaces of the name and the attributes of `el`, with `scope` holding the
/// bindings in scope there, other than RDF, XML and no namespace. A prefix nothing declares makes
/// the packet malformed.
fn register_names(el: &El, scope: &Scope, registry: &mut Registry) -> Result<(), XmpError> {
    let names = std::iter::once((el.name.as_str(), true)).chain(attrs(el).into_iter().map(|(k, _)| (k, false)));
    for (name, element) in names {
        let (ns, _) = resolve(name, scope, element).ok_or(XmpError::Malformed)?;
        if !ns.is_empty() && ns != RDF && ns != XML {
            registry.register(&ns, name.split_once(':').map_or("ns", |(p, _)| p))?;
        }
    }
    Ok(())
}

/// Registers the namespaces the elements inside `el` use, as [`register_names`] does.
fn register_nested(el: &El, scope: &mut Scope, registry: &mut Registry) -> Result<(), XmpError> {
    for c in el.elements() {
        let mark = scope.len();
        push_decls(c, scope);
        let r = register_names(c, scope, registry).and_then(|()| register_nested(c, scope, registry));
        scope.truncate(mark);
        r?;
    }
    Ok(())
}

/// The elements a written packet holds around a property.
const PROPERTY_DEPTH: usize = 3;

/// The elements `el` nests, itself included.
fn height(el: &El) -> usize {
    1 + el.elements().map(height).max().unwrap_or(0)
}

/// The array of simple items the only child of a property element holds, when it is one.
fn array_of(children: &[&El], scope: &mut Scope) -> Option<Value> {
    let [container] = children else { return None };
    let mark = scope.len();
    push_decls(container, scope);
    let form = [Form::Bag, Form::Seq, Form::Alt].into_iter().find(|f| is_named(&container.name, scope, true, RDF, &f.element()[4..]));
    let mut items = Vec::new();
    let ok = form.is_some() && attrs(container).is_empty() && text_of(container).trim_matches([' ', '\t', '\r', '\n']).is_empty() && {
        container.elements().all(|li| {
            let inner = scope.len();
            push_decls(li, scope);
            let mut lang = None;
            let mut simple = is_named(&li.name, scope, true, RDF, "li") && li.elements().next().is_none();
            for (k, v) in attrs(li) {
                if is_named(k, scope, false, XML, "lang") {
                    lang = Some(v.to_string());
                } else {
                    simple = false;
                }
            }
            scope.truncate(inner);
            if simple {
                items.push(Item { text: text_of(li), lang });
            }
            simple
        })
    };
    scope.truncate(mark);
    match (ok, form) {
        (true, Some(form)) => Some(Value::Array { form, items }),
        _ => None,
    }
}

/// A value kept as the XML it was read as, refused when the element written for it would hold more
/// than [`MAX_ATTRS`] attributes or declarations in scope, which a packet could then not read back.
fn other(p: &El, own: &[(&str, &str)], children: &[&El], scope: &mut Scope, mark: usize, (budget, keep): (usize, bool)) -> Result<Value, XmpError> {
    let (options, text) = match tree::shape(p, scope).or_else(|| qualified_value(own, children, scope)) {
        Some(found) => found,
        None => kept_form(p, own, children, scope),
    };
    let mut xml = Fragment { text: String::new(), bytes: 0, budget: budget.saturating_sub(text.as_ref().map_or(0, String::len)), keep };
    let added = write_fragment(p, scope, mark, &mut xml)?;
    let decls = added + nested_decls(p);
    if p.attrs.len() + added > MAX_ATTRS || decls > MAX_ATTRS {
        return Err(XmpError::TooLarge);
    }
    Ok(Value::Other { xml: xml.text, expanded_bytes: xml.bytes, options, text, decls })
}

/// The most namespace declarations `el` and the elements inside it put in scope at one element.
fn nested_decls(el: &El) -> usize {
    el.ns_decls().count() + el.elements().map(nested_decls).max().unwrap_or(0)
}

/// The array form of the container `el`, read with the prefixes it declares itself.
fn container_form(el: &El, scope: &mut Scope) -> Option<Form> {
    let inner = scope.len();
    push_decls(el, scope);
    let form = [Form::Bag, Form::Seq, Form::Alt].into_iter().find(|f| is_named(&el.name, scope, true, RDF, &f.element()[4..]));
    scope.truncate(inner);
    form
}

/// The options and text of a kept value that is not in the `rdf:value` form.
fn kept_form(p: &El, own: &[(&str, &str)], children: &[&El], scope: &mut Scope) -> (u32, Option<String>) {
    let form = children.first().and_then(|c| container_form(c, scope));
    let resource = own.iter().find(|(k, _)| is_named(k, scope, false, RDF, "resource")).map(|(_, v)| (*v).to_string());
    let lang = own.iter().any(|(k, _)| is_named(k, scope, false, XML, "lang"));
    // An empty property element whose attributes are fields is a structure.
    let fields = own.iter().any(|(k, _)| lookup(k, scope, false).is_some_and(|(ns, _)| !ns.is_empty() && ns != RDF && ns != XML));
    match form {
        Some(f) if children.len() == 1 => (option_bits(f.options(), fields, lang), None),
        _ if !children.is_empty() || own.iter().any(|(k, _)| is_named(k, scope, false, RDF, "parseType")) => (PROP_IS_STRUCT, None),
        _ if fields && resource.is_none() && !p.children.iter().any(is_stray_text) => (PROP_IS_STRUCT, None),
        _ => {
            let uri = if resource.is_some() { PROP_VALUE_IS_URI } else { 0 };
            (PROP_HAS_QUALIFIERS | uri | if lang { PROP_HAS_LANG } else { 0 }, Some(resource.unwrap_or_else(|| text_of(p))))
        }
    }
}

/// The options and text of a value with qualifiers in the `rdf:value` form (XMP Specification
/// Part 1, 7.9.2.5): `rdf:value` and the qualifiers are the fields of the property, written with
/// `rdf:parseType="Resource"`, in its one `rdf:Description`, or as the attributes of an empty
/// property element. `None` for a value in another form.
fn qualified_value(own: &[(&str, &str)], children: &[&El], scope: &mut Scope) -> Option<(u32, Option<String>)> {
    let lang = if own.iter().any(|(k, _)| is_named(k, scope, false, XML, "lang")) { PROP_HAS_LANG | PROP_HAS_QUALIFIERS } else { 0 };
    let resource_type = own.iter().any(|(k, v)| is_named(k, scope, false, RDF, "parseType") && *v == "Resource");
    let found = if children.is_empty() || resource_type {
        value_field(children, own, scope)
    } else if let [d] = children {
        let mark = scope.len();
        push_decls(d, scope);
        let found = if is_named(&d.name, scope, true, RDF, "Description") {
            let fields: Vec<&El> = d.elements().collect();
            value_field(&fields, &attrs(d), scope)
        } else {
            None
        };
        scope.truncate(mark);
        found
    } else {
        None
    };
    found.map(|(options, text)| (options | lang, text))
}

/// The options and text the `rdf:value` among the field elements `fields` and the attributes
/// `held` of one structure gives; the other fields and the attributes outside the RDF namespace
/// are its qualifiers.
fn value_field(fields: &[&El], held: &[(&str, &str)], scope: &mut Scope) -> Option<(u32, Option<String>)> {
    let is_rdf = |k: &str, scope: &Scope| lookup(k, scope, false).is_some_and(|(ns, _)| ns == RDF);
    let lang_in = |list: &[(&str, &str)], scope: &Scope| list.iter().any(|(k, _)| is_named(k, scope, false, XML, "lang"));
    let mut qualifiers = held.iter().any(|(k, _)| !is_rdf(k, scope));
    let mut lang = lang_in(held, scope);
    if let Some((_, text)) = held.iter().find(|(k, _)| is_named(k, scope, false, RDF, "value")) {
        qualifiers |= !fields.is_empty();
        return Some((option_bits(0, qualifiers, lang), Some((*text).to_string())));
    }
    let at = fields.iter().position(|f| {
        let mark = scope.len();
        push_decls(f, scope);
        let found = is_named(&f.name, scope, true, RDF, "value");
        scope.truncate(mark);
        found
    })?;
    let value = fields.get(at)?;
    qualifiers |= fields.len() > 1;
    let mark = scope.len();
    push_decls(value, scope);
    let own = attrs(value);
    lang |= lang_in(&own, scope);
    let resource = own.iter().find(|(k, _)| is_named(k, scope, false, RDF, "resource")).map(|(_, v)| (*v).to_string());
    let inner: Vec<&El> = value.elements().collect();
    let found = match inner.as_slice() {
        [] => match resource {
            Some(uri) => (PROP_VALUE_IS_URI, Some(uri)),
            None => (0, Some(text_of(value))),
        },
        [c] => match container_form(c, scope) {
            Some(f) => (f.options(), None),
            None => (PROP_IS_STRUCT, None),
        },
        _ => (PROP_IS_STRUCT, None),
    };
    scope.truncate(mark);
    Some((option_bits(found.0, qualifiers, lang), found.1))
}

/// `options` with [`PROP_HAS_QUALIFIERS`] when the value has `qualifiers`, and with
/// [`PROP_HAS_LANG`] as well when one of them is `xml:lang`.
fn option_bits(options: u32, qualifiers: bool, lang: bool) -> u32 {
    let qualifiers = if qualifiers || lang { PROP_HAS_QUALIFIERS } else { 0 };
    options | qualifiers | if lang { PROP_HAS_LANG } else { 0 }
}

#[cfg(test)]
std::thread_local! {
    static FRAGMENT_BYTES_WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Fragment {
    text: String,
    bytes: usize,
    budget: usize,
    keep: bool,
}

impl Fragment {
    fn push(&mut self, text: &str) -> Result<(), XmpError> {
        if text.len() > self.budget.saturating_sub(self.bytes) {
            return Err(XmpError::Heap);
        }
        self.bytes += text.len();
        if self.keep {
            self.text.push_str(text);
            #[cfg(test)]
            FRAGMENT_BYTES_WRITTEN.with(|bytes| bytes.set(bytes.get() + text.len()));
        }
        Ok(())
    }

    fn escaped(&mut self, text: &str, attribute: bool) -> Result<(), XmpError> {
        let mut escaped = String::new();
        for character in text.chars() {
            let mut buffer = [0; 4];
            let character = character.encode_utf8(&mut buffer);
            if attribute {
                craft_xml::push_esc_attr(&mut escaped, character);
            } else {
                craft_xml::push_esc(&mut escaped, character);
            }
            self.push(&escaped)?;
            escaped.clear();
        }
        Ok(())
    }
}

/// Writes `p` and its inherited namespace bindings, the first `mark` of `scope`, within the
/// remaining property budget.
fn write_fragment(p: &El, scope: &Scope, mark: usize, out: &mut Fragment) -> Result<usize, XmpError> {
    let outer = scope.bindings.get(..mark).unwrap_or(&[]);
    let mut used: Vec<String> = Vec::new();
    collect_prefixes(p, scope, &mut used);
    let own: Vec<&str> = p.ns_decls().map(|(prefix, _)| prefix).collect();
    // Past the most comparisons, `used` can lack a prefix.
    if !scope.compare(used.len().saturating_mul(own.len() + outer.len())) {
        return Err(XmpError::TooLarge);
    }
    out.push("<")?;
    out.push(&p.name)?;
    let mut added = 0;
    let mut rdf = RdfPrefixes::default();
    for prefix in used.iter().filter(|u| !own.contains(&u.as_str())) {
        if let Some((_, uri)) = outer.iter().rev().find(|(q, _)| q == prefix) {
            added += 1;
            rdf.declare(prefix, uri);
            if prefix.is_empty() {
                out.push(" xmlns=\"")?;
            } else {
                out.push(" xmlns:")?;
                out.push(prefix)?;
                out.push("=\"")?;
            }
            out.escaped(uri, true)?;
            out.push("\"")?;
        }
    }
    write_rest(p, false, &mut rdf, out)?;
    Ok(added)
}

/// The prefixes the names of `el` and the elements inside it use, `""` for an unprefixed element.
fn collect_prefixes(el: &El, scope: &Scope, used: &mut Vec<String>) {
    let mut add = |prefix: &str| {
        if prefix != "xml" && scope.compare(used.len()) && !used.iter().any(|u| u == prefix) {
            used.push(prefix.to_string());
        }
    };
    add(el.name.split_once(':').map_or("", |(p, _)| p));
    for (k, _) in &el.attrs {
        if let Some((p, _)) = k.split_once(':')
            && p != "xmlns"
        {
            add(p);
        }
    }
    for c in el.elements() {
        collect_prefixes(c, scope, used);
    }
}

/// Which prefixes stand for the RDF namespace at an element. A lookup does not depend on how many are in
/// scope.
#[derive(Default)]
struct RdfPrefixes<'a> {
    /// For each declared prefix whether it stands for RDF, the innermost declaration last.
    bound: HashMap<&'a str, Vec<bool>>,
}

impl<'a> RdfPrefixes<'a> {
    fn declare(&mut self, prefix: &'a str, uri: &str) {
        self.bound.entry(prefix).or_default().push(uri == RDF);
    }

    /// Takes the declarations among the attributes of an element into scope.
    fn enter(&mut self, attributes: impl Iterator<Item = (&'a str, &'a str)>) {
        for (name, uri) in attributes {
            if let Some(prefix) = name.strip_prefix("xmlns:") {
                self.declare(prefix, uri);
            }
        }
    }

    /// Undoes [`Self::enter`] for the same attributes.
    fn leave(&mut self, attributes: impl Iterator<Item = (&'a str, &'a str)>) {
        for (name, _) in attributes {
            let Some(prefix) = name.strip_prefix("xmlns:") else { continue };
            if let Some(all) = self.bound.get_mut(prefix) {
                all.pop();
                // Only the prefixes in scope take room.
                if all.is_empty() {
                    self.bound.remove(prefix);
                }
            }
        }
    }

    /// Does the attribute `name` keep the blank text inside its element: an `xml:space="preserve"`, or an
    /// `rdf:parseType` other than `Resource`, whose content is not RDF? RDF/XML (6.1.2) reads a
    /// `parseType` without a prefix, as old documents have it, like `rdf:parseType`.
    fn keeps_blanks(&self, name: &str, value: &str) -> bool {
        let is_rdf = |prefix: &str| self.bound.get(prefix).and_then(|all| all.last()) == Some(&true);
        match name.split_once(':') {
            Some(("xml", "space")) => value == "preserve",
            Some((prefix, "parseType")) => value != "Resource" && !is_decl(name) && is_rdf(prefix),
            None => name == "parseType" && value != "Resource",
            _ => false,
        }
    }
}

/// The names and values of the attributes of `el`.
fn all_attrs(el: &El) -> impl Iterator<Item = (&str, &str)> {
    el.attrs.iter().map(|(k, v)| (k.as_str(), v.as_str()))
}

/// Writes the attributes, the children and the end tag of `el`, whose name is already written. Blank
/// text between elements is left out, unless `whole` or the element keeps it: one that holds
/// other text as well keeps all the text inside it, and so does one with an attribute
/// [`RdfPrefixes::keeps_blanks`] names. The text of an element without elements is its value and stays.
/// `rdf` has the prefixes in scope around `el`.
fn write_rest<'a>(el: &'a El, whole: bool, rdf: &mut RdfPrefixes<'a>, out: &mut Fragment) -> Result<(), XmpError> {
    for (k, v) in &el.attrs {
        out.push(" ")?;
        out.push(k)?;
        out.push("=\"")?;
        out.escaped(v, true)?;
        out.push("\"")?;
    }
    if el.children.is_empty() {
        return out.push("/>");
    }
    out.push(">")?;
    let parent = el.elements().next().is_some();
    rdf.enter(all_attrs(el));
    let whole = whole || all_attrs(el).any(|(k, v)| rdf.keeps_blanks(k, v)) || parent && el.children.iter().any(is_stray_text);
    for n in &el.children {
        match n {
            Node::El(c) => {
                out.push("<")?;
                out.push(&c.name)?;
                write_rest(c, whole, rdf, out)?;
            }
            Node::Text(_) | Node::CData(_) if parent && !whole => {}
            Node::Text(t) | Node::CData(t) => out.escaped(t, false)?,
            Node::Pi { .. } | Node::Comment(_) => {}
        }
    }
    rdf.leave(all_attrs(el));
    out.push("</")?;
    out.push(&el.name)?;
    out.push(">")
}

/// Text written while keeping to [`MAX_BYTES`].
struct Out(String);

impl Out {
    fn push(&mut self, s: &str) -> Result<(), XmpError> {
        if self.0.len().saturating_add(s.len()) > MAX_BYTES {
            return Err(XmpError::TooLarge);
        }
        self.0.push_str(s);
        #[cfg(test)]
        PACKET_BYTES_WRITTEN.with(|bytes| bytes.set(bytes.get() + s.len()));
        Ok(())
    }

    fn text(&mut self, s: &str) -> Result<(), XmpError> {
        push_escaped(s, false, |piece| self.push(piece))
    }

    fn attr(&mut self, s: &str) -> Result<(), XmpError> {
        push_escaped(s, true, |piece| self.push(piece))
    }
}

/// The most bytes of a text [`push_escaped`] escapes at once.
const ESCAPED_AT_ONCE: usize = 1 << 16;

/// Gives `push` the pieces of `text` escaped for an attribute or for an element. The pieces are
/// short, so a text that does not fit is refused before most of it is copied.
fn push_escaped(text: &str, attribute: bool, mut push: impl FnMut(&str) -> Result<(), XmpError>) -> Result<(), XmpError> {
    let mut rest = text;
    while !rest.is_empty() {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(ESCAPED_AT_ONCE));
        push(&if attribute { craft_xml::esc_attr(piece) } else { craft_xml::esc(piece) })?;
        rest = after;
    }
    Ok(())
}

/// Tests: `meta` as an XMP packet in the default layout, with a writable packet wrapper or without
/// one ([`write::write`]).
#[cfg(test)]
pub(crate) fn serialize(meta: &Meta, registry: &Registry, wrapper: bool) -> Result<String, XmpError> {
    write::write(meta, registry, &alias::Aliases::default(), &write::Layout { wrapper, ..write::Layout::default() })
}

/// Where a packet lies in a file's bytes: from the start of its `<?xpacket begin=` to the end of
/// its `<?xpacket end=…?>`, and whether its wrapper marks it writable (`end="w"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketSpan {
    pub start: usize,
    pub end: usize,
    pub writeable: bool,
}

/// The characters of whitespace padding just before the `<?xpacket end=` trailer of `packet` (XMP
/// Specification Part 1, 7.3), or 0 when it has no trailer or no metadata before it.
pub(crate) fn pad_size(packet: &str) -> usize {
    let before = trailer(packet).ok().flatten().map_or("", |(before, _)| before);
    before.len() - before.trim_end_matches([' ', '\t', '\r', '\n']).len()
}

/// Does the wrapper around the whole text `packet` leave it writable? One with no wrapper has no mark
/// that makes it read only. A text that is not well-formed or has no `rdf:RDF` is searched for its marks
/// as [`find_packet`] does.
pub fn is_packet_writeable(packet: &str) -> bool {
    match trailer(packet) {
        Ok(found) => found.is_none_or(|(_, writeable)| writeable),
        Err(_) => find_packet(packet.as_bytes()).is_none_or(|span| span.writeable),
    }
}

/// The text before the `<?xpacket end=` trailer of the wrapper around the metadata of `packet`, and
/// whether the trailer is `end="w"`. The marks in a comment, in a CDATA section, inside the metadata or
/// around another element are not the wrapper's. `None` when there is none, and an error when the text
/// before it is not well-formed or no metadata is found.
fn trailer(packet: &str) -> Result<Option<(&str, bool)>, XmpError> {
    let options = Options { names: Names::AsWritten, doctype: Doctype::Reject, unknown_entity: UnknownEntity::Error, ..Options::default() }.strict();
    let mut events = options.events(packet.as_bytes());
    let mut depth = 0usize;
    // For each prefix whether it stands for the RDF namespace, innermost last, and the prefixes with the
    // depth that declares them. One lookup finds a prefix, however many are in scope.
    let mut bound: HashMap<String, Vec<bool>> = HashMap::new();
    let mut declared: Vec<(usize, String)> = Vec::new();
    // The depth of the wrapper's header, and whether the metadata has started.
    let (mut wrapper, mut rooted): (Option<usize>, bool) = (None, false);
    loop {
        let event = match events.next() {
            Ok(Some(event)) => Ok(event),
            Ok(None) => break,
            Err(error) => Err(error),
        };
        match event {
            Ok(craft_xml::Event::Start { name, attrs }) => {
                depth += 1;
                for (key, uri) in attrs.iter().filter(|(key, _)| is_decl(key)) {
                    let prefix = key.strip_prefix("xmlns:").unwrap_or_default().to_string();
                    bound.entry(prefix.clone()).or_default().push(uri == RDF);
                    declared.push((depth, prefix));
                }
                let (prefix, local) = name.split_once(':').unwrap_or(("", &name));
                // A prefix that nothing declares may be meant for RDF.
                rooted |= local == "RDF" && bound.get(prefix).and_then(|all| all.last()).map_or(!prefix.is_empty(), |rdf| *rdf);
            }
            Ok(craft_xml::Event::End { .. }) => {
                while let Some((_, prefix)) = declared.pop_if(|(at, _)| *at == depth) {
                    bound.get_mut(&prefix).and_then(Vec::pop);
                }
                depth = depth.saturating_sub(1);
                wrapper = wrapper.filter(|at| *at <= depth);
            }
            Ok(craft_xml::Event::Pi { target, data }) if target == "xpacket" => {
                if data.starts_with("begin=") {
                    if !rooted && wrapper.is_none_or(|at| at == depth) {
                        let ids = [format!("id=\"{WRAPPER_ID}\""), format!("id='{WRAPPER_ID}'")];
                        wrapper = ids.iter().any(|id| data.contains(id)).then_some(depth);
                    }
                } else if wrapper == Some(depth) && !rooted {
                    // It is around something else.
                    wrapper = None;
                } else if wrapper == Some(depth) {
                    let writeable = match data.trim_end_matches([' ', '\t', '\r', '\n']) {
                        "end=\"r\"" | "end='r'" => false,
                        "end=\"w\"" | "end='w'" => true,
                        _ => continue,
                    };
                    return Ok(packet.get(..events.span().start).map(|before| (before, writeable)));
                }
            }
            Err(_) => return Err(XmpError::Malformed),
            _ => {}
        }
    }
    if depth == 0 && rooted { Ok(None) } else { Err(XmpError::Malformed) }
}

/// The first UTF-8 packet in `bytes` that has both ends of its wrapper (XMP Specification Part 1,
/// 7.3), or `None`. A start is a `<?xpacket begin=` whose header holds the wrapper's `id` within
/// [`MAX_HEADER`] bytes. A start with no end before the next start is skipped, and so is a trailer
/// that does not close before the next start. Inside a packet, a start or a trailer in a CDATA
/// section or a comment is text, and a packet that is not UTF-8 is passed over for the next one. A
/// section that does not close, or whose end follows a trailer and then a start, is read as text, so
/// a later packet's start is not hidden in it. The scan takes time in proportion to the length of
/// `bytes`.
pub fn find_packet(bytes: &[u8]) -> Option<PacketSpan> {
    const BEGIN: &[u8] = b"<?xpacket begin=";
    const END: &[u8] = b"<?xpacket end=";
    const SECTIONS: [(&[u8], &[u8]); 2] = [(b"<![CDATA[", b"]]>"), (b"<!--", b"-->")];
    let len = bytes.len();
    let rest = |at: usize| bytes.get(at..).unwrap_or_default();
    let ids = [format!("id=\"{WRAPPER_ID}\""), format!("id='{WRAPPER_ID}'")];
    let is_start = |at: usize| {
        rest(at).starts_with(BEGIN) && {
            let head = bytes.get(at..len.min(at.saturating_add(MAX_HEADER))).unwrap_or_default();
            let head = head.windows(2).position(|w| w == b"?>").and_then(|close| head.get(..close)).unwrap_or_default();
            ids.iter().any(|id| head.windows(id.len()).any(|w| w == id.as_bytes()))
        }
    };
    // Every start, in order.
    let starts: Vec<usize> = bytes.windows(BEGIN.len()).enumerate().filter(|(at, w)| *w == BEGIN && is_start(*at)).map(|(at, _)| at).collect();
    let start_after = |from: usize| starts.get(starts.partition_point(|&s| s < from)).copied();
    let mut ends = Later::new(END);
    let mut closes = Later::new(b"?>");
    let mut section_ends = SECTIONS.map(|(_, close)| Later::new(close));
    let mut start = None;
    let mut skipped_headers = Vec::new();
    let mut ignored_sections = std::collections::BTreeMap::new();
    let mut xml_trailer = None;
    let mut pos = 0;
    while let Some(at) = rest(pos).iter().position(|&b| b == b'<').map(|i| i + pos) {
        pos = at + 1;
        let here = rest(at);
        if here.starts_with(b"<?") && !here.starts_with(BEGIN) && !here.starts_with(END) {
            let close = closes.find(bytes, at + 2);
            if start.is_some() || close.is_some_and(|close| start_after(at + 2).is_none_or(|begin| begin > close)) {
                if start.is_some()
                    && let Some(close) = close
                {
                    let first = starts.partition_point(|&begin| begin < at + 2);
                    let end = starts.partition_point(|&begin| begin < close);
                    skipped_headers.extend_from_slice(&starts[first..end]);
                }
                pos = close.map_or(len, |close| close + 2);
                continue;
            }
        }
        if starts.binary_search(&at).is_ok() {
            if let Some(from) = start {
                if xml_trailer.as_ref().is_none_or(|(checked, _)| *checked != from) {
                    xml_trailer = Some((from, packet_trailer(&bytes[from..])));
                }
                if let Some((_, Ok((_, end, _)))) = xml_trailer
                    && at < from + end
                {
                    pos = at + BEGIN.len();
                    continue;
                }
            }
            start = Some(at);
            skipped_headers.clear();
            pos = at + BEGIN.len();
            continue;
        }
        let Some(from) = start else {
            // Nothing before the next start matters.
            pos = start_after(pos)?;
            continue;
        };
        if let Some(kind) = SECTIONS.iter().position(|(open, _)| here.starts_with(open)) {
            let (open, close) = SECTIONS[kind];
            let inside = at + open.len();
            let end = section_ends[kind].find(bytes, inside);
            // A trailer and then a start inside the section belong to packets of their own.
            let hides_packet = end.is_some_and(|end| ends.find(bytes, inside).is_some_and(|e| e < end && start_after(e).is_some_and(|s| s < end)));
            if let (Some(end), false) = (end, hides_packet) {
                pos = end + close.len();
                ignored_sections.insert(at, pos);
            }
            continue;
        }
        if !here.starts_with(END) {
            continue;
        }
        let after = at + END.len();
        let close = closes.find(bytes, after)?;
        if let Some(next) = start_after(after).filter(|&next| next < close) {
            start = Some(next);
            skipped_headers.clear();
            pos = next + BEGIN.len();
            continue;
        }
        let trailer_value = std::str::from_utf8(&bytes[after..close]).ok().map(|value| value.trim_end_matches([' ', '\t', '\r', '\n']));
        if !matches!(trailer_value, Some("\"r\"" | "\"w\"" | "'r'" | "'w'")) {
            pos = close + 2;
            continue;
        }
        if xml_trailer.as_ref().is_none_or(|(checked, _)| *checked != from) {
            xml_trailer = Some((from, packet_trailer(&bytes[from..])));
        }
        if let Some((_, Err(Some(next)))) = xml_trailer {
            start = Some(from + next);
            skipped_headers.clear();
            pos = from + next + BEGIN.len();
            continue;
        }
        if let Some((_, Ok((trailer, _, _)))) = xml_trailer
            && from + trailer > at
        {
            pos = from + trailer;
            continue;
        }
        let span = PacketSpan { start: from, end: close + 2, writeable: bytes.get(after + 1) == Some(&b'w') };
        let packet = bytes.get(span.start..span.end)?;
        if std::str::from_utf8(packet).is_ok() {
            let mut selected = span.start;
            if !skipped_headers.is_empty() {
                while let Some(restart) = packet_xml_restart(&bytes[selected..span.end]) {
                    let threshold = selected.saturating_add(restart);
                    let index = skipped_headers.partition_point(|&header| header <= selected || header < threshold);
                    let Some(next) = skipped_headers.get(index).copied().filter(|&header| header < span.end) else { break };
                    selected = next;
                }
            }
            let trailer = if selected == from { xml_trailer.map_or(Err(None), |(_, trailer)| trailer) } else { packet_trailer(&bytes[selected..]) };
            if let Ok((_, end, writeable)) = trailer {
                return Some(PacketSpan { start: selected, end: selected + end, writeable });
            }
            if let Err(Some(next)) = trailer {
                start = Some(selected + next);
                skipped_headers.clear();
                pos = selected + next + BEGIN.len();
                continue;
            }
            return Some(PacketSpan { start: selected, ..span });
        }
        let mut checked = span.start;
        let mut last_invalid = span.start;
        while let Err(error) = std::str::from_utf8(&bytes[checked..span.end]) {
            checked += error.valid_up_to() + error.error_len().unwrap_or(1);
            last_invalid = checked;
        }
        let next = starts[starts.partition_point(|&header| header < last_invalid)..]
            .iter()
            .copied()
            .take_while(|&header| header < span.end)
            .find(|&header| ignored_sections.range(..=header).next_back().is_none_or(|(_, &end)| header >= end));
        if let Some(next) = next {
            start = Some(next);
            skipped_headers.clear();
            pos = next + BEGIN.len();
            continue;
        }
        start = None;
        pos = span.end;
    }
    None
}

fn packet_trailer(packet: &[u8]) -> Result<(usize, usize, bool), Option<usize>> {
    let options = Options { names: Names::AsWritten, doctype: Doctype::Reject, unknown_entity: UnknownEntity::Literal, ..Options::default() };
    let mut events = options.events(packet);
    let mut depth = 0usize;
    let ids = [format!("id=\"{WRAPPER_ID}\""), format!("id='{WRAPPER_ID}'")];
    while let Some(event) = events.next().map_err(|_| None)? {
        let span = events.span();
        #[cfg(test)]
        PACKET_XML_READ_BYTES.with(|bytes| bytes.set(bytes.get() + span.len()));
        match event {
            craft_xml::Event::Start { .. } => depth += 1,
            craft_xml::Event::End { .. } => {
                depth = depth.saturating_sub(1);
            }
            craft_xml::Event::Pi { target, data } if depth == 0 && target == "xpacket" => {
                if span.start != 0 && span.len() <= MAX_HEADER && data.starts_with("begin=") && ids.iter().any(|id| data.contains(id)) {
                    return Err(Some(span.start));
                }
                match data.trim_end_matches([' ', '\t', '\r', '\n']) {
                    "end=\"r\"" | "end='r'" => return Ok((span.start, span.end, false)),
                    "end=\"w\"" | "end='w'" => return Ok((span.start, span.end, true)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Err(None)
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static PACKET_XML_READ_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn packet_xml_restart(packet: &[u8]) -> Option<usize> {
    let options = Options { names: Names::AsWritten, doctype: Doctype::Reject, unknown_entity: UnknownEntity::Error, ..Options::default() }.strict();
    let mut events = options.events(packet);
    let mut open = Vec::new();
    let mut complete = None;
    loop {
        let event = match events.next() {
            Ok(Some(event)) => Ok(event),
            Ok(None) => break,
            Err(error) => Err(error),
        };
        let span = events.span();
        #[cfg(test)]
        PACKET_XML_READ_BYTES.with(|bytes| bytes.set(bytes.get() + span.len()));
        match event {
            Ok(craft_xml::Event::Start { .. }) => open.push(span.start),
            Ok(craft_xml::Event::End { .. }) => {
                open.pop();
                if open.is_empty() {
                    complete = Some(span.end);
                }
            }
            Err(_) => {
                return Some(if span.start == packet.len() {
                    open.last().map_or(span.end, |start| start + 1)
                } else if open.is_empty() {
                    complete.unwrap_or(span.end)
                } else {
                    span.end
                });
            }
            _ => {}
        }
    }
    None
}

/// The next place of a marker at or after a given point. While the points do not go back, each
/// search starts past the last one, so the searches together read the bytes about once.
struct Later {
    marker: &'static [u8],
    /// The point of the last search, and what it found.
    from: usize,
    found: Option<usize>,
}

impl Later {
    fn new(marker: &'static [u8]) -> Later {
        Later { marker, from: usize::MAX, found: None }
    }

    fn find(&mut self, bytes: &[u8], from: usize) -> Option<usize> {
        if self.from <= from && self.found.is_none_or(|f| f >= from) {
            return self.found;
        }
        self.from = from;
        self.found = bytes.get(from..).and_then(|r| r.windows(self.marker.len()).position(|w| w == self.marker)).map(|i| i + from);
        self.found
    }
}

#[cfg(test)]
mod fragment_budget_tests {
    use super::*;

    #[test]
    fn expanded_namespace_fragments_stop_before_exceeding_the_heap_budget() {
        let mut declarations = String::new();
        let mut fields = String::new();
        for index in 0..16 {
            declarations.push_str(&format!(" xmlns:n{index}=\"urn:{index}:{}\"", "x".repeat(950)));
            fields.push_str(&format!("<n{index}:field>value</n{index}:field>"));
        }
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:p=\"urn:property\"{declarations}><rdf:Description><p:value rdf:parseType=\"Resource\">{fields}</p:value></rdf:Description></rdf:RDF>"
        );
        let budget = 4096;
        FRAGMENT_BYTES_WRITTEN.with(|bytes| bytes.set(0));
        assert_eq!(parse_within(&packet, &mut Registry::default(), budget), Err(XmpError::Heap));
        let written = FRAGMENT_BYTES_WRITTEN.with(std::cell::Cell::get);
        assert!(written <= budget, "expanded fragment wrote {written} bytes with a {budget}-byte budget");
        let meta = parse_within(&packet, &mut Registry::default(), 64 * 1024).unwrap();
        assert!(meta.props[0].heap_bytes() > budget, "the valid control expands inherited namespace bindings");
        FRAGMENT_BYTES_WRITTEN.with(|bytes| bytes.set(0));
        validate_within(&packet, &mut Registry::default(), 64 * 1024).unwrap();
        assert_eq!(FRAGMENT_BYTES_WRITTEN.with(std::cell::Cell::get), 0, "validation must not retain fragment strings");
        let duplicate = packet.replacen("<p:value rdf:parseType=", "<p:value>first</p:value><p:value rdf:parseType=", 1);
        let meta = parse_within(&duplicate, &mut Registry::default(), 512).unwrap();
        assert_eq!(meta.props[0].value.text(), Some("first"), "a duplicate does not consume retained fragment space");
    }

    /// Reading a packet stops soon after the namespaces of its names have taken the work allowed.
    #[test]
    fn a_packet_is_read_within_its_work() {
        let declarations: String = (0..100).map(|n| format!(" xmlns:n{n}=\"urn:{n}\"")).collect();
        let items = "<rdf:li rdf:parseType=\"Resource\"/>".repeat(1000);
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:p=\"urn:p\"{declarations}><rdf:Description><p:v><rdf:Bag>{items}</rdf:Bag></p:v></rdf:Description></rdf:RDF>"
        );
        let mut registry = Registry::default();
        parse_within(&packet, &mut registry, usize::MAX).unwrap();
        // Each of the 2,000 names of the items is looked up past 100 declarations.
        let whole = registry.take_work();
        assert!(whole > 2000 * 100 * BINDING_BYTES, "{whole}");
        let most = 500 * 100 * BINDING_BYTES;
        let mut registry = Registry::default();
        registry.limit_work(most);
        let _ = parse_within(&packet, &mut registry, usize::MAX);
        let work = registry.take_work();
        assert!(work > most && work < whole, "{work} of {whole}, at most {most}");
    }

    /// The prefixes tried for one namespace stop as soon as they have taken the work allowed, and the
    /// limit ends when the work is taken.
    #[test]
    fn the_prefixes_tried_stop_at_the_work_allowed() {
        let mut registry = Registry::default();
        for n in 0..50 {
            registry.register(&format!("urn:taken:{n}"), "p").unwrap();
        }
        registry.take_work();
        registry.limit_work(10 * TRY_BYTES);
        assert_eq!(registry.registration("urn:new", "p"), Err(XmpError::Namespaces));
        assert_eq!(registry.take_work(), 11 * TRY_BYTES);
        assert_eq!(registry.register("urn:new", "p"), Ok("p_50_".to_string()));
        assert_eq!(registry.take_work(), 51 * TRY_BYTES);
    }

    /// A value whose prefixes were not all looked up is refused, not kept without a declaration.
    #[test]
    fn a_value_read_past_its_work_is_refused() {
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:dc=\"{DC}\"><rdf:Description><dc:v rdf:parseType=\"Resource\"><dc:a>1</dc:a></dc:v></rdf:Description></rdf:RDF>"
        );
        let read = |most: u64| {
            let mut registry = Registry::default();
            registry.limit_work(most);
            let read = parse_within(&packet, &mut registry, usize::MAX);
            (read, registry.take_work())
        };
        let (whole, work) = read(u64::MAX);
        assert_eq!(whole.map(|meta| meta.props.len()), Ok(1));
        // The namespaces are registered, so all the work is comparisons.
        for most in (0..work).step_by(32) {
            let (read, taken) = read(most);
            assert!(read.is_err() && taken > most, "{most} of {work}: {read:?}, {taken}");
        }
        assert!(read(work).0.is_ok());
    }

    /// Each lookup compares the prefixes in scope, so a packet may not declare a prefix longer than one
    /// that is registered, also for a namespace that has a prefix.
    #[test]
    fn a_packet_with_a_long_prefix_is_refused() {
        for (length, read) in [(MAX_PREFIX_BYTES, Ok(1)), (MAX_PREFIX_BYTES + 1, Err(XmpError::TooLarge))] {
            let prefix = "q".repeat(length);
            let packet = format!(
                "<rdf:RDF xmlns:rdf=\"{RDF}\"><rdf:Description><{prefix}:format xmlns:{prefix}=\"{DC}\">v</{prefix}:format></rdf:Description></rdf:RDF>"
            );
            assert_eq!(parse(&packet, &mut Registry::default()).map(|meta| meta.props.len()), read, "{length}");
        }
    }
}
