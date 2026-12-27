//! The HTML a No Image slice holds, read as a browser reads it: its comments ([`without_comments`]) and its tags
//! written as XML ([`xhtml`]).

use std::collections::HashSet;

use craft_xml::{is_name, is_xml_char};

/// The elements whose text a browser takes as it is written: a numeric reference in them stands for no character. Scripts
/// come first ([`super::output::OutputSettings::check_html`]).
pub(super) const RAW_ELEMENTS: [&str; 6] = ["script", "style", "xmp", "iframe", "noembed", "noframes"];

/// The elements without an end tag.
const VOID: &str = "area base basefont bgsound br col embed frame hr img input keygen link meta param source track wbr";

/// The attributes that stand without a value, which XHTML 1.0 writes as `checked="checked"`.
const BOOLEAN: &str = "checked compact declare defer disabled ismap multiple nohref noresize noshade nowrap readonly selected";

/// The elements whose end tag may be left out.
const OPTIONAL_END: &str = "p li dt dd option optgroup rt rp td th tr tbody thead tfoot caption colgroup";

/// The elements whose start tag ends an open `p`.
const ENDS_P: &str = "address article aside blockquote center dd details dialog dir div dl dt fieldset figcaption figure footer form h1 h2 \
                      h3 h4 h5 h6 header hgroup hr li listing main menu nav ol p plaintext pre search section summary table ul xmp";

/// The MathML elements, which stay MathML in a text element of a declared MathML namespace.
const MATH_ELEMENTS: &str = "annotation annotation-xml maction menclose merror mfenced mfrac mglyph mi mmultiscripts mn mo mover mpadded \
                             mphantom mprescripts mroot mrow ms mspace msqrt mstyle msub msubsup msup mtable mtd mtext mtr munder \
                             munderover none semantics";

/// The SVG elements whose names have uppercase letters, which a browser reads in any case.
const SVG_ELEMENTS: &str = "altGlyph altGlyphDef altGlyphItem animateColor animateMotion animateTransform clipPath feBlend feColorMatrix \
                            feComponentTransfer feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight feDropShadow \
                            feFlood feFuncA feFuncB feFuncG feFuncR feGaussianBlur feImage feMerge feMergeNode feMorphology feOffset \
                            fePointLight feSpecularLighting feSpotLight feTile feTurbulence foreignObject glyphRef linearGradient \
                            radialGradient textPath";

/// The attributes of SVG and MathML whose names have uppercase letters, which a browser reads in any case.
const FOREIGN_ATTRIBUTES: &str = "attributeName attributeType baseFrequency baseProfile calcMode clipPathUnits definitionURL diffuseConstant \
                                  edgeMode filterUnits glyphRef gradientTransform gradientUnits kernelMatrix kernelUnitLength keyPoints \
                                  keySplines keyTimes lengthAdjust limitingConeAngle markerHeight markerUnits markerWidth maskContentUnits \
                                  maskUnits numOctaves pathLength patternContentUnits patternTransform patternUnits pointsAtX pointsAtY \
                                  pointsAtZ preserveAlpha preserveAspectRatio primitiveUnits refX refY repeatCount repeatDur \
                                  requiredExtensions requiredFeatures specularConstant specularExponent spreadMethod startOffset \
                                  stdDeviation stitchTiles surfaceScale systemLanguage tableValues targetX targetY textLength viewBox \
                                  viewTarget xChannelSelector yChannelSelector zoomAndPan";

/// The most namespace prefixes declared at one place.
const MAX_PREFIXES: usize = 64;

/// Whether `word` is one of the `words`, which spaces separate.
fn one_of(words: &str, word: &str) -> bool {
    words.split(' ').any(|w| w == word)
}

/// The length of the start of `s` whose characters are all `of`.
fn span(s: &str, of: impl Fn(char) -> bool) -> usize {
    s.find(|c: char| !of(c)).unwrap_or(s.len())
}

fn space(c: char) -> bool {
    c.is_ascii_whitespace()
}

/// An attribute as it is written.
struct Attribute<'a> {
    /// What stands before the name: white space and slashes.
    before: &'a str,
    name: &'a str,
    value: Option<&'a str>,
    /// The quotes around the value.
    quote: Option<char>,
}

impl Attribute<'_> {
    /// Whether XML allows what stands before the name, and the value but for its references.
    fn is_xml(&self) -> bool {
        !self.before.is_empty() && !self.before.contains('/') && self.quote.is_some() && self.value.is_some_and(|value| !value.contains('<'))
    }
}

/// The attributes of a tag, up to its `>`.
pub(super) struct Attributes<'a> {
    list: Vec<Attribute<'a>>,
    /// What stands between the last attribute and the `>`.
    tail: &'a str,
    /// What follows the tag.
    pub(super) rest: &'a str,
}

impl<'a> Attributes<'a> {
    /// The value of the attribute `name`, as it is written.
    fn value(&self, name: &str) -> Option<&'a str> {
        self.list.iter().find(|attribute| attribute.name.eq_ignore_ascii_case(name)).and_then(|attribute| attribute.value)
    }
}

/// The attributes `html` starts with, when their tag ends in `html`. A `>` in a quoted value does not end the tag.
pub(super) fn attributes(html: &str) -> Option<Attributes<'_>> {
    let mut list = vec![];
    let mut at = 0;
    loop {
        let from = at;
        at += span(&html[at..], |c| space(c) || c == '/');
        let before = &html[from..at];
        let first = html[at..].chars().next()?;
        if first == '>' {
            return Some(Attributes { list, tail: before, rest: &html[at + 1..] });
        }
        let from = at;
        // A `=` here starts a name.
        at += first.len_utf8();
        at += span(&html[at..], |c| !space(c) && !matches!(c, '/' | '>' | '='));
        let name = &html[from..at];
        let equals = at + span(&html[at..], space);
        if !html[equals..].starts_with('=') {
            list.push(Attribute { before, name, value: None, quote: None });
            continue;
        }
        at = equals + 1;
        at += span(&html[at..], space);
        let quote = html[at..].chars().next().filter(|c| matches!(c, '"' | '\''));
        let value = match quote {
            Some(quote) => {
                at += 1;
                let value = &html[at..at + html[at..].find(quote)?];
                at += value.len() + 1;
                value
            }
            None => {
                let value = &html[at..at + span(&html[at..], |c| !space(c) && c != '>')];
                at += value.len();
                value
            }
        };
        list.push(Attribute { before, name, value: Some(value), quote });
    }
}

/// The text of the comment whose `<!--` `html` follows, and what follows the comment. `None` when it does not end. As in
/// a browser, `<!-->` and `<!--->` are whole comments, and `--!>` ends one too.
fn comment(html: &str) -> Option<(&str, &str)> {
    if let Some(rest) = html.strip_prefix('>').or_else(|| html.strip_prefix("->")) {
        return Some(("", rest));
    }
    let mut at = 0;
    while let Some(i) = html[at..].find("--") {
        let end = at + i;
        let after = &html[end + 2..];
        if let Some(rest) = after.strip_prefix('>').or_else(|| after.strip_prefix("!>")) {
            return Some((&html[..end], rest));
        }
        at = end + 1;
    }
    None
}

/// Where the end tag of the element `name`, which holds text only, starts in `html` (in lowercase).
fn end_of_text(html: &str, name: &str) -> Option<usize> {
    html.match_indices("</").map(|(i, _)| i).find(|i| is_end_tag(&html[*i..], name))
}

/// [`end_of_text`] as XML has it: a CDATA section, a comment or an instruction holds no end tag.
fn end_past_sections(html: &str, name: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        at += html[at..].find('<')?;
        let rest = &html[at..];
        if is_end_tag(rest, name) {
            return Some(at);
        }
        at += section_len(rest).unwrap_or(1);
    }
}

/// The length of the CDATA section (in lowercase), the comment or the instruction that well-formed markup starts with.
fn section_len(xml: &str) -> Option<usize> {
    let (start, end) = [("<![cdata[", "]]>"), ("<!--", "-->"), ("<?", "?>")].into_iter().find(|(start, _)| xml.starts_with(start))?;
    Some(start.len() + xml[start.len()..].find(end)? + end.len())
}

/// Whether `html` (in lowercase) starts with an end tag of the element `name`.
fn is_end_tag(html: &str, name: &str) -> bool {
    let after = html.strip_prefix("</").and_then(|tag| tag.strip_prefix(name));
    after.is_some_and(|rest| rest.starts_with(|c: char| space(c) || matches!(c, '/' | '>')))
}

/// The name of the tag `html` starts with, after its `<` or `</`; empty when no tag starts there.
fn tag_name(html: &str) -> &str {
    let len = if html.starts_with(|c: char| c.is_ascii_alphabetic()) { span(html, |c| !space(c) && !matches!(c, '/' | '>')) } else { 0 };
    &html[..len]
}

/// `html` (in lowercase) with the text of its comments left out. A `<!--` in an attribute, a script or a text field starts
/// none. From the first place on where that depends on more than the tags before it (a title or a style sheet in SVG and
/// MathML, or a script with a `<!--`), all is left as it is.
pub(super) fn without_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    let mut foreign = 0;
    while let Some(i) = rest.find('<') {
        let (text, markup) = rest.split_at(i);
        out.push_str(text);
        rest = markup;
        if let Some(body) = markup.strip_prefix("<!--") {
            // An empty comment stays, which keeps the texts around it apart.
            out.push_str("<!---->");
            let Some((_, after)) = comment(body) else { return out };
            rest = after;
            continue;
        }
        let Some(after) = after_markup(markup, &mut foreign) else { break };
        out.push_str(&markup[..markup.len() - after.len()]);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// What follows the tag, the declaration or the lone `<` that `html` (in lowercase) starts with, and the text of an
/// element that holds text only. `None` when that is not sure. `foreign` counts the open SVG and MathML elements.
fn after_markup<'a>(html: &'a str, foreign: &mut usize) -> Option<&'a str> {
    let inner = &html[1..];
    let (end, tag) = inner.strip_prefix('/').map_or((false, inner), |tag| (true, tag));
    let name = tag_name(tag);
    if name.is_empty() {
        // XML reads a CDATA section and an instruction to their own ends, which an XHTML page keeps.
        if inner.starts_with('?') || inner.starts_with("![cdata[") {
            return None;
        }
        // `<!x` and `</3` are read as comments up to the next `>`.
        return if end || inner.starts_with('!') { inner.split_once('>').map(|(_, rest)| rest) } else { Some(inner) };
    }
    let Attributes { tail, rest: after, .. } = attributes(&tag[name.len()..])?;
    let holds_text = matches!(name, "textarea" | "title" | "noscript" | "plaintext") || RAW_ELEMENTS.contains(&name);
    match name {
        "svg" | "math" => {
            *foreign = if end { foreign.saturating_sub(1) } else { *foreign + usize::from(!tail.ends_with('/')) };
            Some(after)
        }
        _ if end => Some(after),
        // SVG and MathML read the text of these as markup.
        _ if holds_text && *foreign > 0 => None,
        "plaintext" => None,
        "textarea" | "title" | "noscript" => end_of_text(after, name).map(|i| &after[i..]),
        _ if RAW_ELEMENTS.contains(&name) => {
            let (text, rest) = after.split_at(end_of_text(after, name)?);
            (name != "script" || !text.contains("<!--")).then_some(rest)
        }
        _ => Some(after),
    }
}

/// Why markup cannot be written as XML.
type Reason = &'static str;

const NOT_XML: Reason = "it is not XML";
const NOT_CLOSED: Reason = "an element or a tag is not closed";
const WRONG_END: Reason = "an end tag does not close the element that was opened last";
const PREFIX: Reason = "a name has a prefix that is not declared";
const RAW_TEXT: Reason = "a script or another element holds text that XML reads another way";
const CONTROL: Reason = "it has a control character";

/// The slice markup `html` as well-formed XML: tags in lowercase, closed and with quoted attributes, an `&` that starts no
/// reference escaped, and named characters as numeric references. Elements stay where the tags put them, and none are
/// added. Markup whose structure an XML reader accepts is tried as XML first: `<a/>` holds nothing and `<br> </br>` is
/// one line break. The HTML passes handle markup that the XML check or pass rejects. In both, a script, a style sheet and
/// a text field hold text only. The error is why there is none.
pub(super) fn xhtml(html: &str) -> Result<String, Reason> {
    if !html.chars().all(is_xml_char) {
        return Err(CONTROL);
    }
    let lower = html.to_ascii_lowercase();
    let write = |pass| Writer::new(html, &lower, pass, false).write();
    // The check leaves out references because the writer fixes or refuses them.
    let is_xml = is_read(&html.replace('&', "&amp;"));
    let xml = if is_xml { write(Pass::KeepSlash) } else { Err(NOT_XML) };
    let xml = xml.or_else(|_| write(Pass::ExplicitEnds)).or_else(|_| write(Pass::AddEnds))?;
    if is_read(&xml) { Ok(xml) } else { Err("an XML reader does not accept it") }
}

/// Whether an XML reader reads the element content `xml`.
fn is_read(xml: &str) -> bool {
    let limits = craft_xml::Limits { max_depth: usize::MAX, ..craft_xml::Limits::DEFAULT };
    let options = craft_xml::Options::default().strict().with_limits(limits);
    let element = format!("<div>{xml}</div>");
    let mut events = options.events(element.as_bytes());
    loop {
        match events.next() {
            Ok(Some(_)) => {}
            read => return read.is_ok(),
        }
    }
}

/// The namespace an element of a page has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    Html,
    Svg,
    Math,
    /// One that the markup declares.
    Other,
}

impl Space {
    /// The namespaces a browser gives without a declaration.
    const KNOWN: [Space; 3] = [Space::Html, Space::Svg, Space::Math];

    fn uri(self) -> &'static str {
        match self {
            Space::Html => "http://www.w3.org/1999/xhtml",
            Space::Svg => "http://www.w3.org/2000/svg",
            Space::Math => "http://www.w3.org/1998/Math/MathML",
            Space::Other => "",
        }
    }

    /// The namespace `uri`.
    fn of(uri: &str) -> Self {
        Self::KNOWN.into_iter().find(|space| space.uri() == uri).unwrap_or(Space::Other)
    }

    /// The name `written` as a browser reads it here: in lowercase, but for the `names` of SVG and MathML.
    fn name(self, written: &str, names: &str) -> String {
        match self {
            Space::Html => written.to_ascii_lowercase(),
            Space::Svg | Space::Math => {
                names.split(' ').find(|name| name.eq_ignore_ascii_case(written)).map_or_else(|| written.to_ascii_lowercase(), str::to_string)
            }
            Space::Other => written.to_string(),
        }
    }
}

struct Open {
    name: String,
    space: Space,
    /// The markup declares `space`, on this element or on one around it.
    declared: bool,
    /// An SVG or MathML element whose content is HTML.
    holds_html: bool,
    /// How many of [`Writer::prefixes`] stand outside of it.
    prefixes: usize,
}

/// How tags close elements.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// As in XML, a slash closes any element, and an element of [`VOID`] may have a matching end tag after white space,
    /// comments and instructions. An element of [`VOID`] that holds text, such as `<br>x</br>`, is read as HTML. What XML
    /// does not allow is an error.
    KeepSlash,
    /// As in HTML, where a slash closes no element that has an end tag. Every end tag is there.
    ExplicitEnds,
    /// As in HTML, with the end tags that are left out.
    AddEnds,
}

/// Writes markup as XML ([`xhtml`]).
struct Writer<'a> {
    html: &'a str,
    /// `html` in lowercase.
    lower: &'a str,
    /// How much of `html` is written.
    at: usize,
    out: String,
    open: Vec<Open>,
    /// The namespace prefixes declared by the open elements.
    prefixes: Vec<&'a str>,
    pass: Pass,
    /// `html` is the text of a [`RAW_ELEMENTS`] element, which holds no other.
    raw: bool,
}

impl<'a> Writer<'a> {
    fn new(html: &'a str, lower: &'a str, pass: Pass, raw: bool) -> Self {
        Self { html, lower, at: 0, out: String::with_capacity(html.len()), open: vec![], prefixes: vec![], pass, raw }
    }

    fn write(mut self) -> Result<String, Reason> {
        while self.at < self.html.len() {
            let rest = &self.html[self.at..];
            let text = &rest[..rest.find('<').unwrap_or(rest.len())];
            if text.is_empty() {
                self.markup(rest)?;
            } else {
                self.text(text)?;
            }
        }
        if !self.open.is_empty() && self.pass != Pass::AddEnds {
            return Err(NOT_CLOSED);
        }
        self.close_to(0);
        Ok(self.out)
    }

    /// Go on at `rest`, the end of the markup.
    fn go_to(&mut self, rest: &str) {
        self.at = self.html.len() - rest.len();
    }

    /// The next `text`, in which a browser reads no tag.
    fn text(&mut self, text: &str) -> Result<(), Reason> {
        if self.pass == Pass::KeepSlash && text.contains("]]>") {
            return Err(NOT_XML);
        }
        self.out.push_str(&references(text, false)?.replace('<', "&lt;").replace("]]>", "]]&gt;"));
        self.at += text.len();
        Ok(())
    }

    /// What `rest`, the end of the markup, starts with: a tag, a comment, a CDATA section, an instruction or a lone `<`.
    fn markup(&mut self, rest: &'a str) -> Result<(), Reason> {
        let inner = &rest[1..];
        if let Some(body) = rest.strip_prefix("<!--") {
            return self.write_comment(body);
        }
        if rest.starts_with("<![CDATA[") {
            return self.verbatim(rest, "]]>");
        }
        if let Some(instruction) = inner.strip_prefix('?') {
            let target = &instruction[..span(instruction, |c| !space(c) && c != '?')];
            let whole = instruction[target.len()..].starts_with(space) || instruction[target.len()..].starts_with("?>");
            if whole && is_name(target) && !target.eq_ignore_ascii_case("xml") {
                return self.verbatim(rest, "?>");
            }
        }
        if inner.starts_with('%') {
            return Err("it has server code");
        }
        if let Some(end) = inner.strip_prefix('/')
            && !tag_name(end).is_empty()
        {
            return self.end_tag(end);
        }
        if !tag_name(inner).is_empty() {
            return self.start_tag(inner);
        }
        // A tag in XML, but text or a comment in HTML.
        if inner.strip_prefix('/').unwrap_or(inner).starts_with(|c: char| !c.is_ascii() && c.is_alphabetic()) {
            return Err("a tag has a name HTML does not accept");
        }
        if self.pass == Pass::KeepSlash {
            return Err(NOT_XML);
        }
        // Read as a comment up to the next `>`.
        if inner.starts_with(['!', '?', '/']) {
            let (text, after) = inner.split_once('>').ok_or(NOT_CLOSED)?;
            self.comment(text.strip_prefix(['!', '/']).unwrap_or(text));
            self.go_to(after);
            return Ok(());
        }
        self.text("<")
    }

    /// Write the comment whose opening delimiter precedes `body`.
    fn write_comment(&mut self, body: &str) -> Result<(), Reason> {
        let (text, after) = if self.pass == Pass::KeepSlash {
            body.split_once("-->").filter(|(text, _)| !text.contains("--") && !text.ends_with('-')).ok_or(NOT_XML)?
        } else {
            match comment(body) {
                Some(read) => read,
                None if self.pass == Pass::AddEnds => (body, ""),
                None => return Err(NOT_CLOSED),
            }
        };
        self.comment(text);
        self.go_to(after);
        Ok(())
    }

    /// `rest` up to its first `end`, as it is.
    fn verbatim(&mut self, rest: &str, end: &str) -> Result<(), Reason> {
        let len = rest.find(end).ok_or(NOT_CLOSED)? + end.len();
        self.out.push_str(&rest[..len]);
        self.at += len;
        Ok(())
    }

    /// A comment, with a space between two hyphens and after a last one.
    fn comment(&mut self, text: &str) {
        self.out.push_str("<!--");
        let mut hyphen = false;
        for c in text.chars() {
            if hyphen && c == '-' {
                self.out.push(' ');
            }
            self.out.push(c);
            hyphen = c == '-';
        }
        self.out.push_str(if hyphen { " -->" } else { "-->" });
    }

    /// Whether names with the prefix `prefix` may stand here.
    fn declared(&self, prefix: &str) -> bool {
        prefix == "xml" || self.prefixes.contains(&prefix)
    }

    /// The end tag whose name `html` starts with.
    fn end_tag(&mut self, html: &str) -> Result<(), Reason> {
        let name = tag_name(html);
        let rest = attributes(&html[name.len()..]).ok_or(NOT_CLOSED)?.rest;
        self.go_to(rest);
        let mut closed = None;
        for (i, open) in self.open.iter().enumerate().rev() {
            if open.name.eq_ignore_ascii_case(name) {
                closed = Some(i);
                break;
            }
            if self.pass != Pass::AddEnds || open.space != Space::Html || !one_of(OPTIONAL_END, &open.name) {
                break;
            }
        }
        match closed {
            Some(i) => self.close_to(i),
            None if self.pass == Pass::AddEnds && name.eq_ignore_ascii_case("br") => self.out.push_str("<br />"),
            // A browser leaves it out: there is nothing to close.
            None if self.pass == Pass::AddEnds && one_of(VOID, &name.to_ascii_lowercase()) => {}
            None => return Err(WRONG_END),
        }
        Ok(())
    }

    /// Close the open elements but the first `count`.
    fn close_to(&mut self, count: usize) {
        for open in self.open.drain(count..).rev() {
            self.out.push_str("</");
            self.out.push_str(&open.name);
            self.out.push('>');
            self.prefixes.truncate(open.prefixes);
        }
    }

    /// Close the elements that the start tag `name` ends.
    fn close_ended_by(&mut self, name: &str) {
        let ended = |(_, open): &(usize, &Open)| open.space == Space::Html && one_of(OPTIONAL_END, &open.name);
        let last = self.open.iter().enumerate().rev().take_while(ended).filter(|(_, open)| ends(name, &open.name)).last();
        if let Some((i, _)) = last {
            self.close_to(i);
        }
    }

    /// The start tag whose name `html` starts with, and the text of an element that holds text only.
    fn start_tag(&mut self, html: &'a str) -> Result<(), Reason> {
        let written = tag_name(html);
        let tag = attributes(&html[written.len()..]).ok_or(NOT_CLOSED)?;
        self.go_to(tag.rest);
        let around = self.open.last().map_or(Space::Html, |open| open.space);
        let space = self.space(written, &tag);
        // A name with a prefix is as it is written.
        let names = if written.contains(':') { Space::Other } else { space };
        let html = names == Space::Html;
        let name = names.name(written, SVG_ELEMENTS);
        if self.pass == Pass::AddEnds && html {
            self.close_ended_by(&name);
        }
        let prefixes = self.prefixes.len();
        self.declare(&tag)?;
        if !is_name(&name) {
            return Err("a tag has a name XML does not accept");
        }
        if let Some((prefix, local)) = name.split_once(':')
            && (!self.declared(prefix) || local.contains(':') || !is_name(local))
        {
            return Err(PREFIX);
        }
        self.out.push('<');
        self.out.push_str(&name);
        self.attributes(&tag, names, (space != around).then_some(space.uri()))?;
        let void = html && one_of(VOID, &name);
        let slash = tag.tail.ends_with('/');
        let closed = slash && (!html || void || self.pass == Pass::KeepSlash);
        let blank = tag.tail.trim_end_matches('/');
        let blank = if blank.contains('/') || (slash && !closed) { "" } else { blank };
        if closed || void {
            self.out.push_str(if closed { blank } else { " " });
            self.out.push_str("/>");
            self.prefixes.truncate(prefixes);
            if !slash && self.pass == Pass::KeepSlash {
                self.skip_end(&name);
            }
            return Ok(());
        }
        self.out.push_str(blank);
        self.out.push('>');
        let declared = tag.value("xmlns").is_some() || (space == around && self.open.last().is_some_and(|open| open.declared));
        self.open.push(Open { name: name.clone(), space, declared, holds_html: holds_html(names, &name, &tag), prefixes });
        if html { self.held_text(&name, &tag) } else { Ok(()) }
    }

    /// Skip a matching end tag for `name` when only white space, comments and instructions stand before it. The comments
    /// and the instructions are written after the element.
    fn skip_end(&mut self, name: &str) {
        let html = self.html;
        let mut rest = html[self.at..].trim_start_matches(space);
        let mut kept = String::new();
        // A CDATA section is text.
        while !rest.starts_with("<![")
            && let Some(len) = section_len(rest)
        {
            let (part, after) = rest.split_at(len);
            kept.push_str(part);
            rest = after.trim_start_matches(space);
        }
        if let Some(end) = rest.strip_prefix("</")
            && tag_name(end).eq_ignore_ascii_case(name)
            && let Some(tag) = attributes(&end[name.len()..])
        {
            self.out.push_str(&kept);
            self.go_to(tag.rest);
        }
    }

    /// The namespace of names without a prefix in the element `name` that `tag` opens here.
    fn space(&self, name: &str, tag: &Attributes<'_>) -> Space {
        if let Some(uri) = tag.value("xmlns") {
            return Space::of(uri);
        }
        // XML reads the names in a declared namespace as names of it. HTML in SVG and MathML is still told by its place, and
        // an `annotation-xml` that holds HTML says so.
        let stays_math = |open: &Open| open.space == Space::Math && open.declared && open.name != "annotation-xml" && one_of(MATH_ELEMENTS, name);
        if self.pass == Pass::KeepSlash
            && let Some(open) = self.open.last()
            && (open.space == Space::Other || stays_math(open))
        {
            return open.space;
        }
        match (name.to_ascii_lowercase().as_str(), self.open.last()) {
            // In SVG and MathML these two are elements of it, except where HTML stands and for an `svg` in an `annotation-xml`.
            (name @ ("svg" | "math"), Some(open))
                if matches!(open.space, Space::Svg | Space::Math) && !open.holds_html && (open.name.as_str(), name) != ("annotation-xml", "svg") =>
            {
                open.space
            }
            ("svg", _) => Space::Svg,
            ("math", _) => Space::Math,
            // These two stay MathML in its text elements.
            (name, Some(open)) if open.holds_html && !matches!(name, "mglyph" | "malignmark") => Space::Html,
            (_, Some(open)) => open.space,
            (_, None) => Space::Html,
        }
    }

    /// The namespace prefixes `tag` declares.
    fn declare(&mut self, tag: &Attributes<'a>) -> Result<(), Reason> {
        for attribute in &tag.list {
            let Some(prefix) = attribute.name.strip_prefix("xmlns:") else { continue };
            if !is_name(prefix) || prefix.contains(':') || attribute.value.is_none_or(str::is_empty) || self.prefixes.len() >= MAX_PREFIXES {
                return Err(PREFIX);
            }
            self.prefixes.push(prefix);
        }
        Ok(())
    }

    /// The attributes of `tag`, whose names are read as in the namespace `names`, with the namespace `uri` when it is not
    /// the one around the element.
    fn attributes(&mut self, tag: &Attributes<'a>, names: Space, uri: Option<&str>) -> Result<(), Reason> {
        if self.pass == Pass::KeepSlash && !tag.list.iter().all(Attribute::is_xml) {
            return Err(NOT_XML);
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut xlink = false;
        for attribute in &tag.list {
            let names = if attribute.name.contains(':') { Space::Other } else { names };
            let name = names.name(attribute.name, FOREIGN_ATTRIBUTES);
            if !is_name(&name) {
                return Err("an attribute has a name XML does not accept");
            }
            match name.split_once(':') {
                None | Some(("xmlns", _)) => {}
                Some((_, local)) if local.contains(':') || !is_name(local) => return Err(PREFIX),
                Some((prefix, _)) if self.declared(prefix) => {}
                // A browser knows this one without its declaration.
                Some(("xlink", _)) => xlink = true,
                Some(_) => return Err(PREFIX),
            }
            // A browser leaves out an attribute that is there already.
            if seen.contains(&name) {
                continue;
            }
            let value = attribute.value.unwrap_or(if one_of(BOOLEAN, &name) { &name } else { "" });
            let mut value = references(value, true)?.replace('<', "&lt;");
            if self.pass != Pass::KeepSlash && value.contains(['\r', '\n', '\t']) {
                // XML reads literal line ends and tabs as spaces.
                value = value.replace("\r\n", "\n").replace(['\r', '\n'], "&#10;").replace('\t', "&#9;");
            }
            if attribute.quote.is_none() {
                value = value.replace('"', "&quot;");
            }
            let quote = attribute.quote.unwrap_or('"');
            let before = if attribute.before.is_empty() || attribute.before.contains('/') { " " } else { attribute.before };
            self.out.push_str(before);
            self.out.push_str(&name);
            self.out.push('=');
            self.out.push(quote);
            self.out.push_str(&value);
            self.out.push(quote);
            seen.insert(name);
        }
        if let Some(uri) = uri.filter(|_| !seen.contains("xmlns")) {
            self.out.push_str(&format!(" xmlns=\"{uri}\""));
        }
        if xlink {
            self.out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
            self.prefixes.push("xlink");
        }
        Ok(())
    }

    /// The text of the element `name` that `tag` opened, when it holds text only.
    fn held_text(&mut self, name: &str, tag: &Attributes<'_>) -> Result<(), Reason> {
        let raw = RAW_ELEMENTS.contains(&name);
        if !raw && !matches!(name, "textarea" | "title") {
            return Ok(());
        }
        let end = if self.pass == Pass::KeepSlash { end_past_sections } else { end_of_text };
        let len = match end(&self.lower[self.at..], name) {
            Some(len) => len,
            None if self.pass == Pass::AddEnds => self.html.len() - self.at,
            None => return Err(NOT_CLOSED),
        };
        let text = &self.html[self.at..self.at + len];
        if !raw {
            // XML reads a CDATA section as text of the field.
            if self.pass == Pass::KeepSlash && has_only_sections(text) {
                let lower = &self.lower[self.at..self.at + len];
                self.out.push_str(&Writer::new(text, lower, Pass::KeepSlash, true).write()?);
                self.at += len;
                return Ok(());
            }
            return self.text(text);
        }
        if self.raw || (name == "xmp" && text.contains(['<', '&'])) {
            return Err(RAW_TEXT);
        }
        let lower = &self.lower[self.at..self.at + len];
        // A browser ends such a script at a later end tag.
        if name == "script" && lower.split_once("<!--").is_some_and(|(_, after)| after.contains("<script")) {
            return Err(RAW_TEXT);
        }
        let code = name == "style" || (name == "script" && is_program(tag));
        // HTML reads ampersands in programs literally. XML allows references.
        let special = text.contains('<') || (self.pass != Pass::KeepSlash && text.contains('&'));
        let may_keep = !code || !special || text.contains("<![CDATA[");
        // Data has no comments to put a CDATA section in.
        if name == "script" && !code && special {
            return Err(RAW_TEXT);
        }
        if may_keep && Writer::new(text, lower, Pass::KeepSlash, true).write().is_ok_and(|xml| xml == text) {
            self.out.push_str(text);
        } else if code && !text.contains("]]>") {
            // XML reads the text as it is, and the script or the style sheet has only comments more.
            for part in ["/*<![CDATA[*/", text, "/*]]>*/"] {
                self.out.push_str(part);
            }
        } else {
            return Err(RAW_TEXT);
        }
        self.at += len;
        Ok(())
    }
}

/// Whether `text` has CDATA sections and no other markup.
fn has_only_sections(text: &str) -> bool {
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        let Some((_, after)) = rest[i..].strip_prefix("<![CDATA[").and_then(|section| section.split_once("]]>")) else { return false };
        rest = after;
    }
    rest.len() < text.len()
}

/// Whether the content of the element `name` of the namespace `space`, which `tag` opens, is HTML although the element is
/// SVG or MathML.
fn holds_html(space: Space, name: &str, tag: &Attributes<'_>) -> bool {
    match space {
        Space::Svg => matches!(name, "foreignObject" | "desc" | "title"),
        Space::Math if name == "annotation-xml" => {
            let encoding = tag.value("encoding").unwrap_or_default().to_ascii_lowercase();
            matches!(encoding.as_str(), "text/html" | "application/xhtml+xml")
        }
        Space::Math => matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext"),
        Space::Html | Space::Other => false,
    }
}

/// Whether the script that `tag` opens is a program, which can have comments, by its `type`.
fn is_program(tag: &Attributes<'_>) -> bool {
    let kind = tag.value("type").unwrap_or_default().trim().to_ascii_lowercase();
    kind.is_empty() || kind == "module" || kind.ends_with("/javascript") || kind.ends_with("/x-javascript") || kind.ends_with("/ecmascript")
}

/// Whether the start tag `start` ends the open element `open`, one of [`OPTIONAL_END`].
fn ends(start: &str, open: &str) -> bool {
    let by = match open {
        "p" => ENDS_P,
        "li" => "li",
        "dt" | "dd" => "dt dd",
        "option" => "option optgroup hr",
        "optgroup" => "optgroup hr",
        "rt" | "rp" => "rt rp",
        "td" | "th" => "td th tr tbody thead tfoot",
        "caption" | "colgroup" => "caption colgroup td th tr tbody thead tfoot",
        "tr" => "tr tbody thead tfoot",
        _ => "tbody thead tfoot",
    };
    one_of(by, start)
}

/// `text`, or the value of an attribute, with its references as XML has them: named characters by number, and an `&` that
/// starts no reference as `&amp;`.
fn references(text: &str, attribute: bool) -> Result<String, Reason> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let (reference, len) = reference(after, attribute)?;
        out.push_str(&reference);
        rest = &after[len..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The reference that follows an `&` in XML, and how much of `after` it stands for.
fn reference(after: &str, attribute: bool) -> Result<(String, usize), Reason> {
    let name = &after[..span(after, |c| c.is_ascii_alphanumeric())];
    let read = craft_html::reference(after, attribute);
    if !name.is_empty() && after[name.len()..].starts_with(';') && read.is_none_or(|(_, len)| len <= name.len()) {
        return Err("it has a character name that is not known");
    }
    let Some((c, len)) = read else { return Ok(("&amp;".into(), 0)) };
    if !is_xml_char(c) {
        return Err(CONTROL);
    }
    let written = &after[..len];
    // The five names and the numbers of XML stay. XML reads `&#X41;` as no reference and `&#150;` as another character.
    let kept = written.strip_suffix(';').is_some_and(|name| !name.starts_with("#X") && craft_xml::entity(name) == Some(c));
    Ok((if kept { format!("&{written}") } else { format!("&#{};", u32::from(c)) }, len))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Session;

    /// Reads the element with the content `xml` with a strict XML reader.
    fn read(xml: &str) -> craft_xml::El {
        let options = craft_xml::Options { doctype: craft_xml::Doctype::Reject, ..Default::default() }.strict();
        options.parse(format!("<div>{xml}</div>").as_bytes()).unwrap_or_else(|e| panic!("{e}: {xml}"))
    }

    /// The page of an export whose only slice is a No Image slice with `text`, and the export's warnings.
    fn page(text: &str, output: serde_json::Value) -> (String, serde_json::Value) {
        let mut s = Session::new();
        let mut run = |id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
        run("file.new", json!({"width": 40, "height": 30}));
        run("shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
        run("object.slice.create", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
        run("object.slice.options", json!({"kind": "noImage", "name": "intro", "text": text}));
        let r = run("document.exportForWeb", json!({"output": "html", "outputSettings": output}));
        let bytes = vectorcraft_format::base64_decode(r["files"][0]["dataBase64"].as_str().unwrap()).unwrap();
        (String::from_utf8(bytes).unwrap(), r["warnings"].clone())
    }

    #[test]
    fn an_xhtml_page_with_slice_html_is_well_formed() {
        for (text, content) in [
            ("First<br>Second", "First<br />Second"),
            ("<IMG SRC=x.png ismap>", "<img src=\"x.png\" ismap=\"ismap\" />"),
            ("<p>One<p>Two", "<p>One</p><p>Two</p>"),
            ("a&nbsp;b & c&mdash;d", "a&#160;b &amp; c&#8212;d"),
        ] {
            let (html, warnings) = page(text, json!({"xhtml": true}));
            let root = craft_xml::Options::default().strict().parse(html.as_bytes()).unwrap_or_else(|e| panic!("{e}: {html}"));
            assert!(root.is("html"), "{html}");
            assert!(html.contains(&format!(">{content}</div>")), "{html}");
            assert_eq!(warnings, json!([]), "{text}");
            // An HTML page keeps the text as it is.
            assert!(page(text, json!({})).0.contains(&format!(">{text}</div>")));
        }
    }

    /// Text that cannot be made well-formed is written as it is, and the warning names the slice.
    #[test]
    fn slice_html_that_xml_cannot_hold_is_kept_with_a_warning() {
        let (html, warnings) = page("<b><i>x</b></i>", json!({"xhtml": true}));
        assert!(html.contains("><b><i>x</b></i></div>"), "{html}");
        assert_eq!(warnings.as_array().map(Vec::len), Some(1), "{warnings}");
        let warning = warnings[0].as_str().unwrap();
        assert!(warning.contains("`intro`") && warning.contains(WRONG_END), "{warning}");
        assert_eq!(page("<b><i>x</b></i>", json!({})).1, json!([]));
    }

    #[test]
    fn well_formed_markup_keeps_its_text() {
        for html in [
            "",
            "plain > text &amp; &#233; &#xe9; &lt;",
            "<p class='a \"b\"'\n   title=\"x>y\">a<br/>b<br />c</p>",
            "<p><b><div>x</div></b></p>",
            "<a id=\"b\"/>c",
            "<!-- a - b --><![CDATA[a < b]]><?php echo 1 > 2 ?>",
            "<textarea>a &amp; <![CDATA[a < b]]> c</textarea>",
            "<script type=\"text/javascript\">//<![CDATA[\nif (a < b && c) x();\n//]]></script>",
            "<script>if (a &lt; b) f();</script>",
            "<iframe src=\"a.html\"><p>No frames</p></iframe>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><linearGradient id=\"g\"/></svg>",
            "<div xmlns:o=\"urn:o\"><o:p o:x=\"1\">a</o:p></div>",
            "<s:svg xmlns:s=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><s:foreignObject/></s:svg>",
            "<Note xmlns=\"urn:n\"><To By=\"a\">b</To></Note>",
            // Names in a declared namespace stay in it.
            "<Note xmlns=\"urn:n\"><svg/><math>a</math></Note>",
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mtext>a<mspace width=\"1em\"/></mtext></math>",
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mrow><svg/></mrow></math>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><g><math/></g></svg>",
            // An end tag in a CDATA section is text.
            "<textarea><![CDATA[</textarea>]]></textarea>",
            "<title>a<![CDATA[</title>]]><![CDATA[b]]></title>",
            "<style>/*<![CDATA[*/ a { content: \"</style>\" } /*]]>*/</style>",
        ] {
            assert_eq!(xhtml(html).as_deref(), Ok(html));
            read(html);
        }
    }

    /// Each of these holds other elements when it is read as HTML.
    #[test]
    fn well_formed_markup_is_read_as_xml() {
        for (html, xml) in [
            ("a<br></br>b", "a<br />b"),
            ("a<br></br><!--> b -->", "a<br /><!--> b -->"),
            ("a<br> </br>b", "a<br />b"),
            ("a<br><!--note--></br>b", "a<br /><!--note-->b"),
            ("a<br> <!--> c --> <?p q?></br>b", "a<br /><!--> c --><?p q?>b"),
            ("<a id = \"b\"/><style><!-- <![CDATA[ --></style>", "<a id=\"b\"/><style><!-- <![CDATA[ --></style>"),
            (
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><annotation-xml encoding=\"text/html\"><mrow/></annotation-xml></math>",
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><annotation-xml encoding=\"text/html\">\
                 <mrow xmlns=\"http://www.w3.org/1999/xhtml\"/></annotation-xml></math>",
            ),
            (
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mtext><b>a</b></mtext></math>",
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mtext><b xmlns=\"http://www.w3.org/1999/xhtml\">a</b></mtext></math>",
            ),
            ("<IMG src=\"x\"></IMG >c", "<img src=\"x\" />c"),
            ("<DIV class=\"a\"/><P>x</P>", "<div class=\"a\"/><p>x</p>"),
            ("<a id = \"b\"/><b>c</b >", "<a id=\"b\"/><b>c</b>"),
            ("<p><a id=\"b\"/>x</p><svg/>", "<p><a id=\"b\"/>x</p><svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            ("<a id=\"b\"/><!-- &nbsp; -->&nbsp;", "<a id=\"b\"/><!-- &nbsp; -->&#160;"),
            ("<a id=\"b\"/><!-- &foo; -->&nbsp;", "<a id=\"b\"/><!-- &foo; -->&#160;"),
        ] {
            assert_eq!(xhtml(html).as_deref(), Ok(xml), "{html}");
            read(xml);
        }
    }

    #[test]
    fn html_is_written_as_xml() {
        for (html, xml) in [
            // Two line breaks in HTML.
            ("a<br></br>b<br>", "a<br /><br />b<br />"),
            // Tags and attributes.
            ("<A HREF=a?b=1&copy=2&lt=3 Title='\"'>x</A >", "<a href=\"a?b=1&amp;copy=2&amp;lt=3\" title='\"'>x</a>"),
            ("<a b=1 B=2 c=\"<\"/d>x</a>", "<a b=\"1\" c=\"&lt;\" d=\"\">x</a>"),
            ("<a id=\"b\"/><span title=\"x < y\">Open</span>", "<a id=\"b\"><span title=\"x &lt; y\">Open</span></a>"),
            ("<a id=\"b\"/><span a=\"x\"b=\"y\">Open</span>", "<a id=\"b\"><span a=\"x\" b=\"y\">Open</span></a>"),
            ("<input disabled value>", "<input disabled=\"disabled\" value=\"\" />"),
            ("a</br>b<img src=x></img>", "a<br />b<img src=\"x\" />"),
            ("<div class=a />b", "<div class=\"a\">b</div>"),
            ("<b title=\"a\r\nb\tc\">d</b><br>", "<b title=\"a&#10;b&#9;c\">d</b><br />"),
            // End tags that are left out.
            ("<ul><li>a<li><p>b</ul>c", "<ul><li>a</li><li><p>b</p></li></ul>c"),
            ("<ul><li>a<ul><li>b</ul><li>c</ul>", "<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>"),
            ("<dl><dt>a<dd>b<dt>c</dl>", "<dl><dt>a</dt><dd>b</dd><dt>c</dt></dl>"),
            ("<table><tr><td>a<td>b<tr><th>c</table>", "<table><tr><td>a</td><td>b</td></tr><tr><th>c</th></tr></table>"),
            ("<p>a<h1>b</h1><b>c", "<p>a</p><h1>b</h1><b>c</b>"),
            // Text and references.
            ("a < b <3 ]]> &copy2 &amp &foo", "a &lt; b &lt;3 ]]&gt; &#169;2 &#38; &amp;foo"),
            ("<a id=\"b\"/>x]]>y", "<a id=\"b\">x]]&gt;y</a>"),
            ("<a id=\"b\"/>x <3/>", "<a id=\"b\">x &lt;3/></a>"),
            ("&#150;&#X41;&#66 &#0; &# &hearts;", "&#8211;&#65;&#66; &#65533; &amp;# &#9829;"),
            ("<br/> &", "<br/> &amp;"),
            ("<textarea />&nbsp;<b>After</b>", "<textarea />&#160;<b>After</b>"),
            // Comments and declarations.
            ("<!--a--b---><!--><!--c--!>d", "<!--a- -b- --><!----><!--c-->d"),
            ("<a id=\"b\"/><!--a--b-->", "<a id=\"b\"><!--a- -b--></a>"),
            ("<a id=\"b\"/><!--a--->", "<a id=\"b\"><!--a- --></a>"),
            ("<a id=\"b\"/><!-->", "<a id=\"b\"><!----></a>"),
            ("<a id=\"b\"/><!--a--!>", "<a id=\"b\"><!--a--></a>"),
            ("<a id=\"b\"/><!--a", "<a id=\"b\"><!--a--></a>"),
            ("<a id=\"b\"/><!x>", "<a id=\"b\"><!--x--></a>"),
            ("<a id=\"b\"/></3>", "<a id=\"b\"><!--3--></a>"),
            ("<a id=\"b\"/><!DOCTYPE html>", "<a id=\"b\"><!--DOCTYPE html--></a>"),
            ("<!DOCTYPE html>a<!--b", "<!--DOCTYPE html-->a<!--b-->"),
            ("<!-- &nbsp; -->&nbsp;", "<!-- &nbsp; -->&#160;"),
            // Elements that hold text only.
            ("<textarea><b>&eacute;</textarea>", "<textarea>&lt;b>&#233;</textarea>"),
            ("<textarea><!-- <![CDATA[ --></textarea>", "<textarea>&lt;!-- &lt;![CDATA[ --></textarea>"),
            ("<textarea><![CDATA[a]]></textarea><br>", "<textarea>&lt;![CDATA[a]]&gt;</textarea><br />"),
            ("<script>if (a < b && c) x();</script>", "<script>/*<![CDATA[*/if (a < b && c) x();/*]]>*/</script>"),
            ("<style><!-- p { color: red } --></style>", "<style>/*<![CDATA[*/<!-- p { color: red } -->/*]]>*/</style>"),
            ("<script>a()</SCRIPT>", "<script>a()</script>"),
            ("<script>a('&amp;')</script>&nbsp;", "<script>a('&amp;')</script>&#160;"),
            ("<script>a('&amp;')</script><br>", "<script>/*<![CDATA[*/a('&amp;')/*]]>*/</script><br />"),
            // Namespaces that a browser gives without a declaration.
            (
                "<svg><use xlink:href=#a /><foreignObject><P>x</P></foreignObject></svg>",
                "<svg xmlns=\"http://www.w3.org/2000/svg\"><use xlink:href=\"#a\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" />\
                 <foreignObject><p xmlns=\"http://www.w3.org/1999/xhtml\">x</p></foreignObject></svg>",
            ),
            (
                "<SVG VIEWBOX='0 0 1 1'><lineargradient ID=g /></SVG>",
                "<svg viewBox='0 0 1 1' xmlns=\"http://www.w3.org/2000/svg\"><linearGradient id=\"g\" /></svg>",
            ),
            (
                "<math><mtext><b class=a>b</b></mtext></math>",
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mtext>\
                 <b class=\"a\" xmlns=\"http://www.w3.org/1999/xhtml\">b</b></mtext></math>",
            ),
        ] {
            assert_eq!(xhtml(html).as_deref(), Ok(xml), "{html}");
            read(xml);
            assert_eq!(xhtml(xml).as_deref(), Ok(xml), "what is written is well-formed: {html}");
        }
    }

    #[test]
    fn markup_that_is_not_xml_is_refused() {
        for (html, reason) in [
            ("<b><i>x</b></i>", WRONG_END),
            ("a</div><div>b", WRONG_END),
            ("<a href=\"x>y", NOT_CLOSED),
            ("<o:p>a</o:p>", PREFIX),
            ("<b v:x=1>a</b>", PREFIX),
            ("<b @click=x>a</b>", "an attribute has a name XML does not accept"),
            ("<Note xmlns=\"urn:n\"><État>a</État></Note>", "a tag has a name HTML does not accept"),
            ("<%= name %>", "it has server code"),
            ("<b xmlns:v=\"urn:v\" xmlns:w=\"urn:v\" v:x=\"1\" w:x=\"2\">a</b>", "an XML reader does not accept it"),
            ("a &foo; b", "it has a character name that is not known"),
            ("a &copyfoo; b", "it has a character name that is not known"),
            ("a\u{b}b", CONTROL),
            ("a&#11;b", CONTROL),
            ("<script type=\"application/json\">{\"a\": \"<b>\"}</script>", RAW_TEXT),
            ("<script type=\"application/json\">{\"a\": \"&amp;\"}</script><br>", RAW_TEXT),
            ("<script>a = b]]> c</script>", RAW_TEXT),
            ("<xmp class=a><b>b</b></xmp>", RAW_TEXT),
            ("<iframe><iframe><b></iframe>", RAW_TEXT),
        ] {
            assert_eq!(xhtml(html), Err(reason), "{html}");
        }
    }

    #[test]
    fn deep_and_unclosed_markup_is_closed() {
        let deep = "<b>".repeat(20_000);
        assert_eq!(xhtml(&deep), Ok(format!("{deep}{}", "</b>".repeat(20_000))));
        assert_eq!(xhtml(&"<iframe>".repeat(20_000)), Err(RAW_TEXT));
    }

    #[test]
    fn comments_are_left_out_where_a_browser_reads_them() {
        for (html, left) in [
            ("a<!-- <style> -->b", "a<!---->b"),
            ("<!--><style>", "<!----><style>"),
            ("<!---><style>", "<!----><style>"),
            ("<!-- a --!><style>", "<!----><style>"),
            ("<b><!-- a", "<b><!---->"),
            // These hold no comment.
            ("<p title=\"<!--\"><style>--></p>", "<p title=\"<!--\"><style>--></p>"),
            ("<textarea><!--</textarea><style>-->", "<textarea><!--</textarea><style>-->"),
            ("<script><!--</script><!--a-->", "<script><!--</script><!--a-->"),
            ("<style><!--</style><!--a--><b>", "<style><!--</style><!----><b>"),
            ("<!x <!--><style>-->", "<!x <!--><style>-->"),
            ("<svg><title><!--</title><style>-->", "<svg><title><!--</title><style>-->"),
            ("<![cdata[a > <!-- b -->]]>", "<![cdata[a > <!-- b -->]]>"),
            // SVG and MathML end.
            ("<svg><g/></svg><style></style><!--a-->", "<svg><g/></svg><style></style><!---->"),
            ("<math/><title>a</title><!--a-->", "<math/><title>a</title><!---->"),
            ("<svg><svg></svg><title><!--</title></svg>-->", "<svg><svg></svg><title><!--</title></svg>-->"),
        ] {
            assert_eq!(without_comments(html), left, "{html}");
        }
    }
}
