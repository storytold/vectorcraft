//! Writing metadata as a packet, in the layout `XMPMeta.serialize` is asked for
//! (<https://extendscript.docsforadobe.dev/scripting-xmp/xmpscript-object-reference/>).
//!
//! VectorCraft's own rules: the indents apply to the elements and the comments of a packet and not
//! to its wrapper, padding goes between the last element and the wrapper's trailer, and a read-only
//! packet has only the padding asked for. In a [`Value::Other`] an element that holds elements alone
//! has each of them on a line. One that also holds text, or has an attribute
//! [`RdfPrefixes::keeps_blanks`] names, is written as it is kept, with all that is inside it.

use std::collections::HashSet;

use super::alias::{Alias, AliasForm, Aliases};
use super::{
    MAX_ATTRS, MAX_BYTES, MAX_DEPTH, MAX_NODES, Meta, Out, PROPERTY_DEPTH, Prop, RDF, RdfPrefixes, Registry, Value, WRAPPER_ID, X, XMP, XmpError,
};

/// The most characters of an indent or a newline.
pub(crate) const MAX_SPACING: usize = 64;
/// The highest level of indentation of the outermost element.
pub(crate) const MAX_BASE_INDENT: usize = 1000;
/// The bytes of padding that leave space for a thumbnail.
pub(crate) const THUMBNAIL_BYTES: usize = 10_000;
/// The padding of a writable packet when none is asked for, the amount XMP Specification Part 1, 7.2,
/// calls reasonable.
pub(crate) const DEFAULT_PADDING: usize = 2000;
/// The characters of a line of padding, its newline included (XMP Specification Part 1, 7.2).
const PADDING_LINE: usize = 100;
/// The level of the items of an array of simple values, the deepest outside a [`Value::Other`].
const ITEM_LEVEL: usize = 5;
/// The most bytes [`parents`] takes for a value, which holds at most [`MAX_NODES`] elements and has at
/// most [`MAX_ATTRS`] declarations in scope at one of them.
pub(crate) const PARENTS_BYTES: usize = MAX_NODES + 128 * MAX_ATTRS;

/// The whitespace before a packet's trailer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Padding {
    /// [`DEFAULT_PADDING`] in a writable packet, or as much of it as [`MAX_BYTES`] leaves room for, and
    /// none in a read-only one.
    Default,
    /// This many characters.
    Add(usize),
    /// As many as make the packet this many bytes long in UTF-8.
    Fill(usize),
}

/// How a packet is written.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    /// Put the metadata in a packet wrapper, without which there is no padding.
    pub(crate) wrapper: bool,
    /// The wrapper marks the packet read only.
    pub(crate) read_only: bool,
    /// Write simple values as attributes of the `rdf:Description`.
    pub(crate) compact: bool,
    /// Add [`THUMBNAIL_BYTES`] of padding when the metadata has no thumbnail.
    pub(crate) thumbnail_pad: bool,
    /// Name each alias whose property has a value in a comment.
    pub(crate) alias_comments: bool,
    pub(crate) padding: Padding,
    /// At most [`MAX_SPACING`] characters of XML whitespace.
    pub(crate) indent: String,
    /// At most [`MAX_SPACING`] characters of XML whitespace.
    pub(crate) newline: String,
    /// The level of the outermost element, at most [`MAX_BASE_INDENT`].
    pub(crate) base_indent: usize,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            wrapper: true,
            read_only: false,
            compact: false,
            thumbnail_pad: false,
            alias_comments: false,
            padding: Padding::Default,
            indent: "  ".into(),
            newline: "\n".into(),
            base_indent: 0,
        }
    }
}

impl Layout {
    /// The characters [`Padding::Default`] stands for.
    fn default_padding(&self) -> usize {
        if self.wrapper && !self.read_only { DEFAULT_PADDING } else { 0 }
    }

    /// The most bytes the indents, the newlines, the comments and the padding add to the packet of
    /// `meta`, up to [`MAX_BYTES`], where writing stops. Goes through the XML of the kept values.
    pub(crate) fn bytes(&self, meta: &Meta, aliases: &Aliases) -> usize {
        let comments = if self.alias_comments { aliases.count() } else { 0 };
        let lines = meta.props.iter().fold(8 + comments, |lines, p| match &p.value {
            Value::Array { items, .. } => lines.saturating_add(4).saturating_add(items.len()),
            Value::Simple { .. } => lines.saturating_add(1),
            Value::Other { .. } => lines,
        });
        let kept = meta.props.iter().fold(0usize, |bytes, p| match &p.value {
            Value::Other { xml, .. } => bytes.saturating_add(self.kept_bytes(xml)),
            Value::Simple { .. } | Value::Array { .. } => bytes,
        });
        let line = self.line_bytes(ITEM_LEVEL);
        // Four times an alias's bytes are more than its comment takes, with two prefixes of the longest
        // length and a space at every hyphen.
        let comments = if self.alias_comments { aliases.bytes().saturating_mul(4) } else { 0 };
        let padding = match self.padding {
            Padding::Default => self.default_padding(),
            Padding::Add(n) | Padding::Fill(n) => n,
        };
        let thumbnail = if self.thumbnail_pad { THUMBNAIL_BYTES } else { 0 };
        [kept, comments, padding, thumbnail].into_iter().fold(lines.saturating_mul(line), usize::saturating_add).min(MAX_BYTES)
    }

    /// The bytes of the indent and the newline of a line at `level` under the outermost element.
    fn line_bytes(&self, level: usize) -> usize {
        self.newline.len() + self.indent.len() * (self.base_indent + level)
    }

    /// The bytes of the indents and the newlines of a kept value, as if none of its elements kept its
    /// blank text: a line for each start tag, and one for each end tag that follows another tag than its
    /// own start tag.
    fn kept_bytes(&self, xml: &str) -> usize {
        let (mut bytes, mut level, mut started) = (0usize, PROPERTY_DEPTH, false);
        for (tag, _) in tags(xml) {
            let end = tag.starts_with('/');
            if end {
                level = level.saturating_sub(1);
            }
            if !(end && started) {
                bytes = bytes.saturating_add(self.line_bytes(level));
            }
            started = !end && !tag.ends_with('/');
            if started {
                level += 1;
            }
        }
        bytes
    }
}

/// The tags of the XML of a [`Value::Other`] without their brackets, each with the text after it. A
/// kept text or attribute escapes `<` and `>`.
fn tags(xml: &str) -> impl Iterator<Item = (&str, &str)> {
    xml.split('<').filter_map(|part| part.split_once('>'))
}

/// The names of the attributes in the start tag `tag` and their values, which stay escaped. A kept
/// attribute is in double quotes and escapes them.
fn attributes(tag: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut parts = tag.split('"');
    std::iter::from_fn(move || {
        let (name, value) = (parts.next()?, parts.next()?);
        Some((name.rsplit(' ').next().unwrap_or(name).trim_end_matches('='), value))
    })
}

/// For each element of `xml` that has an end tag, in the order of the start tags: does it hold
/// elements alone, on lines of their own?
fn parents(xml: &str) -> Vec<bool> {
    struct Open<'a> {
        at: usize,
        tag: &'a str,
        elements: bool,
        whole: bool,
    }
    let mut found = Vec::with_capacity(xml.matches("</").count());
    let mut open: Vec<Open> = Vec::new();
    let mut rdf = RdfPrefixes::default();
    for (tag, text) in tags(xml) {
        if tag.starts_with('/') {
            if let Some(closed) = open.pop() {
                rdf.leave(attributes(closed.tag));
                if let Some(parent) = found.get_mut(closed.at) {
                    *parent = closed.elements && !closed.whole;
                }
            }
        } else {
            if let Some(around) = open.last_mut() {
                around.elements = true;
            }
            if !tag.ends_with('/') {
                rdf.enter(attributes(tag));
                let whole = attributes(tag).any(|(name, value)| rdf.keeps_blanks(name, value));
                open.push(Open { at: found.len(), tag, elements: false, whole });
                found.push(false);
            }
        }
        if let Some(around) = open.last_mut() {
            around.whole |= !text.is_empty();
        }
    }
    found
}

/// A packet being written.
struct Writer<'a> {
    out: Out,
    layout: &'a Layout,
    /// The indent of the deepest level.
    margin: String,
}

impl Writer<'_> {
    /// Starts a line at `level` under the outermost element.
    fn start(&mut self, level: usize) -> Result<(), XmpError> {
        let width = self.layout.indent.len() * (self.layout.base_indent + level);
        self.out.push(self.margin.get(..width).unwrap_or(&self.margin))
    }

    fn end(&mut self) -> Result<(), XmpError> {
        self.out.push(&self.layout.newline)
    }

    fn line(&mut self, level: usize, text: &str) -> Result<(), XmpError> {
        self.start(level)?;
        self.out.push(text)?;
        self.end()
    }

    /// The attribute `name` with a space before it.
    fn attribute(&mut self, name: &str, value: &str) -> Result<(), XmpError> {
        self.out.push(" ")?;
        self.out.push(name)?;
        self.out.push("=\"")?;
        self.out.attr(value)?;
        self.out.push("\"")
    }

    fn property(&mut self, p: &Prop, registry: &Registry) -> Result<(), XmpError> {
        let name = || qualified(registry, &p.ns, &p.name);
        match &p.value {
            Value::Simple { text, uri: false } => {
                let name = name()?;
                self.start(3)?;
                self.out.push(&format!("<{name}>"))?;
                self.out.text(text)?;
                self.out.push(&format!("</{name}>"))?;
                self.end()
            }
            Value::Simple { text, uri: true } => {
                self.start(3)?;
                self.out.push(&format!("<{}", name()?))?;
                self.attribute("rdf:resource", text)?;
                self.out.push("/>")?;
                self.end()
            }
            Value::Array { form, items } => {
                let name = name()?;
                self.line(3, &format!("<{name}>"))?;
                self.line(4, &format!("<{}>", form.element()))?;
                for item in items {
                    self.start(ITEM_LEVEL)?;
                    self.out.push("<rdf:li")?;
                    if let Some(lang) = &item.lang {
                        self.attribute("xml:lang", lang)?;
                    }
                    self.out.push(">")?;
                    self.out.text(&item.text)?;
                    self.out.push("</rdf:li>")?;
                    self.end()?;
                }
                self.line(4, &format!("</{}>", form.element()))?;
                self.line(3, &format!("</{name}>"))
            }
            Value::Other { xml, .. } => self.kept(xml),
        }
    }

    /// Writes the kept value `xml` with a line for each element inside an element that holds elements
    /// alone, and for the end tag of the latter.
    fn kept(&mut self, xml: &str) -> Result<(), XmpError> {
        let mut parents = parents(xml).into_iter();
        // For each open element, whether what it holds is on lines.
        let mut open: Vec<bool> = Vec::new();
        self.start(PROPERTY_DEPTH)?;
        for (tag, text) in tags(xml) {
            let lines = if tag.starts_with('/') { open.pop().unwrap_or(false) } else { open.last().copied().unwrap_or(false) };
            if lines {
                self.end()?;
                self.start(PROPERTY_DEPTH + open.len())?;
            }
            for piece in ["<", tag, ">", text] {
                self.out.push(piece)?;
            }
            if !tag.starts_with('/') && !tag.ends_with('/') {
                let parent = parents.next().unwrap_or(false);
                open.push(parent && open.last().copied().unwrap_or(true));
            }
        }
        self.end()
    }

    /// Writes `count` characters of padding, in lines of [`PADDING_LINE`].
    fn pad(&mut self, count: usize) -> Result<(), XmpError> {
        let spaces = " ".repeat(PADDING_LINE);
        let blank = spaces.get(self.layout.newline.len()..).unwrap_or_default();
        for _ in 0..count / PADDING_LINE {
            self.out.push(blank)?;
            self.end()?;
        }
        self.out.push(spaces.get(..count % PADDING_LINE).unwrap_or_default())
    }
}

fn qualified(registry: &Registry, ns: &str, name: &str) -> Result<String, XmpError> {
    registry.prefix_of(ns).map(|prefix| format!("{prefix}:{name}")).ok_or(XmpError::NoPrefix)
}

/// The aliases to the properties of `meta`, each with its namespace and name, other than an alias
/// `meta` has a property of the same name for.
fn aliases_of<'a>(meta: &'a Meta, aliases: &'a Aliases) -> impl Iterator<Item = (&'a str, &'a str, &'a Alias)> {
    let present: HashSet<(&str, &str)> = meta.props.iter().map(|p| (&*p.ns, p.name.as_str())).collect();
    aliases.iter().filter(move |(ns, name, alias)| present.contains(&(alias.ns.as_str(), alias.name.as_str())) && !present.contains(&(*ns, *name)))
}

/// The comment that names the alias `name` in `ns` and what it stands for.
fn alias_comment(ns: &str, name: &str, alias: &Alias, registry: &Registry) -> Result<String, XmpError> {
    let step = match alias.form {
        AliasForm::Simple => "",
        AliasForm::First(_) => "[1]",
        AliasForm::Default => "[@xml:lang=\"x-default\"]",
    };
    // test-lint: allow joined-values the text is a comment in a file and is not translated
    let words = format!("{} is an alias of {}{step}", qualified(registry, ns, name)?, qualified(registry, &alias.ns, &alias.name)?);
    // A comment cannot hold two hyphens in a row, which a name can.
    let mut comment = String::from("<!-- ");
    let mut last = ' ';
    for c in words.chars() {
        if c == '-' && last == '-' {
            comment.push(' ');
        }
        comment.push(c);
        last = c;
    }
    comment.push_str(" -->");
    Ok(comment)
}

/// The nodes a read of the written `element` counts toward [`MAX_NODES`]: its elements and the
/// stretches of text between their tags. A written text or attribute escapes `<` and `>`, and a comment
/// leaves the text around it in one stretch.
pub(crate) fn nodes(element: &str) -> usize {
    let (mut count, mut text) = (0, false);
    let mut rest = element;
    while let Some((before, from_tag)) = rest.split_once('<') {
        let Some((tag, after)) = from_tag.split_once('>') else { break };
        text |= !before.is_empty();
        if !tag.starts_with("!--") {
            count += usize::from(text) + usize::from(!tag.starts_with('/'));
            text = false;
        }
        rest = after;
    }
    count
}

/// `meta` as an XMP packet: the `x:xmpmeta` element, inside a packet wrapper when `layout` asks for
/// one. A compact packet gives the simple values that are not URIs first, as attributes, as many as
/// one element may have.
pub(crate) fn write(meta: &Meta, registry: &Registry, aliases: &Aliases, layout: &Layout) -> Result<String, XmpError> {
    let mut namespaces: Vec<(&str, &str)> = Vec::new();
    let mut declared = HashSet::new();
    for p in &meta.props {
        // A kept value declares its own namespaces, but its property's must still be registered.
        let prefix = registry.prefix_of(&p.ns).ok_or(XmpError::NoPrefix)?;
        if matches!(p.value, Value::Other { .. }) || !declared.insert(&*p.ns) {
            continue;
        }
        namespaces.push((prefix, &*p.ns));
    }
    // A read takes at most `MAX_ATTRS` declarations in scope at one element: those of `x:xmpmeta`
    // and `rdf:RDF`, a declaration on `rdf:Description` for each namespace, and the declarations of a
    // kept value.
    let around = 2 + namespaces.len();
    let kept = meta.props.iter().map(|p| if let Value::Other { decls, .. } = p.value { decls } else { 0 }).max().unwrap_or(0);
    if around + kept > MAX_ATTRS {
        return Err(XmpError::TooLarge);
    }
    // Beside the declarations, `rdf:about` is an attribute of the `rdf:Description`.
    let room = if layout.compact { MAX_ATTRS.saturating_sub(1 + namespaces.len()) } else { 0 };
    let as_attribute = |p: &&Prop| matches!(p.value, Value::Simple { uri: false, .. });
    let mut named = layout.alias_comments.then(|| aliases_of(meta, aliases)).into_iter().flatten().peekable();

    let margin = layout.indent.repeat(layout.base_indent + MAX_DEPTH);
    let mut w = Writer { out: Out(String::new()), layout, margin };
    if layout.wrapper {
        w.out.push(&format!("<?xpacket begin=\"\u{FEFF}\" id=\"{WRAPPER_ID}\"?>"))?;
        w.end()?;
    }
    let element = w.out.0.len();
    w.line(0, &format!("<x:xmpmeta xmlns:x=\"{X}\">"))?;
    w.line(1, &format!("<rdf:RDF xmlns:rdf=\"{RDF}\">"))?;
    w.start(2)?;
    w.out.push("<rdf:Description")?;
    w.attribute("rdf:about", &meta.about)?;
    for (prefix, uri) in &namespaces {
        w.attribute(&format!("xmlns:{prefix}"), uri)?;
    }
    let mut attributes = 0;
    for p in meta.props.iter().filter(as_attribute).take(room) {
        if let Value::Simple { text, .. } = &p.value {
            w.attribute(&qualified(registry, &p.ns, &p.name)?, text)?;
            attributes += 1;
        }
    }
    if layout.compact && attributes == meta.props.len() && named.peek().is_none() {
        w.out.push("/>")?;
        w.end()?;
    } else {
        w.out.push(">")?;
        w.end()?;
        for (ns, name, alias) in named {
            w.line(3, &alias_comment(ns, name, alias, registry)?)?;
        }
        for p in &meta.props {
            if attributes > 0 && as_attribute(&p) {
                attributes -= 1;
            } else {
                w.property(p, registry)?;
            }
        }
        w.line(2, "</rdf:Description>")?;
    }
    w.line(1, "</rdf:RDF>")?;
    w.start(0)?;
    w.out.push("</x:xmpmeta>")?;
    // The indents and the newlines between elements are nodes too.
    if nodes(w.out.0.get(element..).unwrap_or_default().trim_start()) > MAX_NODES {
        return Err(XmpError::TooLarge);
    }
    if layout.wrapper {
        w.end()?;
        let trailer = if layout.read_only { "<?xpacket end=\"r\"?>" } else { "<?xpacket end=\"w\"?>" };
        let needed = w.out.0.len() + trailer.len();
        let has_thumbnail = || meta.find(XMP, "Thumbnails").or_else(|| meta.find(XMP, "Thumbnail")).is_some();
        let thumbnail = if layout.thumbnail_pad && !has_thumbnail() { THUMBNAIL_BYTES } else { 0 };
        let padding = match layout.padding {
            Padding::Default => layout.default_padding().min(MAX_BYTES.saturating_sub(needed.saturating_add(thumbnail))),
            Padding::Add(count) => count,
            Padding::Fill(length) => length.checked_sub(needed).ok_or(XmpError::Length(needed))?,
        };
        w.pad(padding.saturating_add(thumbnail))?;
        w.out.push(trailer)?;
    }
    Ok(w.out.0)
}
