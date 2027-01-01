//! The objects' URLs (Window › Attributes) as link annotations: a rectangle over each linked
//! object's bounds on the page that opens its URL (ISO 32000-1 §12.5.6.5 Link Annotations, with a
//! URI action, §12.6.4.7). In a tagged file each one also has a `/Link` element in the structure
//! tree ([`crate::tags`]), which names it in an object reference (§14.7.4.3).

use std::collections::HashMap;

use vectorcraft_doc::{NodeId, SliceKind};

use super::{Affine, Exporter, Node, NodeKind, PdfVersion, Rect, SymbolBoxes, krilla};
use crate::tags::{Around, CopiedPlaces, Drawn, LinkTag, PageLinks, Tagging};

/// Most links written on one page: the rest are left out with a warning.
pub(super) const MAX_LINKS: usize = 10_000;

/// Most links written on one page of a PDF 1.3 or 1.4 file: they are one array, `/Annots`, and the PDF writer
/// refuses a longer one there.
const MAX_PDF14_LINKS: usize = 8_191;

/// The warning for the links left out past [`MAX_LINKS`] or [`MAX_PDF14_LINKS`].
pub(crate) const TOO_MANY_LINKS: &str = "a page has more linked objects than a PDF page keeps links for: the rest aren't clickable";

/// Most links in the structure tree of a PDF 1.4 file: its parent tree is one array with two values
/// for each, and the PDF writer refuses an array longer than 8,191 there (the limit in the PDF
/// Reference 1.4, Appendix C).
const MAX_PDF14_TAGGED_LINKS: usize = 4_095;

/// The warning for the links left out of the structure tree past [`MAX_PDF14_TAGGED_LINKS`].
pub(crate) const TOO_MANY_TAGGED_LINKS: &str =
    "the file has more links than the structure tree of a PDF 1.4 file holds: the others written are clickable, but aren't in the structure tree";

/// Does a link open `uri`? Web and mail URLs only, the ones the app's Browser button opens: a URL
/// can come from an imported file, and a `javascript:` or `file:` one has no place in a PDF.
pub(crate) fn opens(uri: &str) -> bool {
    let scheme = uri.trim().split_once(':').map_or("", |(s, _)| s);
    ["http", "https", "mailto"].iter().any(|k| scheme.eq_ignore_ascii_case(k))
}

/// A link to write: its object, the URI it opens, and the area it covers in page space (y down).
pub(super) struct Link {
    object: Drawn,
    /// The innermost link around it, by its place in the page's links.
    outer: Option<usize>,
    uri: String,
    /// The object's own description, in a tagged file ([`description`]).
    description: Option<String>,
    rect: Rect,
}

impl Link {
    /// The link's alternate text: the object's own description, else the address. The order is
    /// VectorCraft's own rule.
    fn alternate(&self) -> &str {
        self.description.as_deref().unwrap_or(&self.uri)
    }
}

/// A link annotation with a place in the structure tree.
pub(super) type TaggedLink = (krilla::tagging::Identifier, LinkTag);

/// The links of a page ([`Exporter::links`]).
#[derive(Default)]
struct Found {
    links: Vec<Link>,
    /// Links were left out past [`MAX_LINKS`].
    more: bool,
    /// The innermost link around each member of the groups inside links that a knockout group can
    /// draw as its own ([`Node::passes_knockout_through`]), in a tagged file.
    members: HashMap<Drawn, usize>,
    places: CopiedPlaces,
    /// The first enclosing link by root place and member ID.
    first_members: HashMap<(usize, NodeId), usize>,
}

/// Where an object stands that links are looked for in ([`Exporter::link_node`]).
#[derive(Clone, Copy)]
struct Place {
    /// The part of the art that shows there.
    within: Rect,
    /// The innermost link around it, by its place in the page's links.
    link: Option<usize>,
    /// The place that contains the object when its art is drawn as a copy.
    copied: Option<usize>,
    /// Whether the object is the clipping path of its parent.
    clipping_path: bool,
}

/// The most encoded bytes of a string the PDF writer accepts in a PDF/A file (ISO 32000-1, Annex C).
pub(crate) const MAX_PDF_STRING_BYTES: usize = 32_767;

/// The description of the image an object slice makes of `n` (Slice Options › Alt), when it fits a
/// PDF string in UTF-16.
fn description(n: &Node) -> Option<String> {
    let options = n.extras().slice.as_deref()?;
    // The UTF-16 byte order mark and each code unit take two bytes.
    let max_units = (MAX_PDF_STRING_BYTES - 2) / 2;
    (options.kind == SliceKind::Image && options.alt.encode_utf16().nth(max_units).is_none() && !options.alt.trim().is_empty())
        .then(|| options.alt.clone())
}

impl Exporter<'_> {
    /// [`Self::links`] of the page about to be drawn. In a tagged file, the type drawn on it is
    /// then counted to the links it is in ([`Exporter::linked`]).
    pub(super) fn start_links(&mut self, area: Rect, to_page: Affine) -> (Vec<Link>, bool) {
        let Found { links, more, members, places, first_members } = self.links(area, to_page);
        self.linked = if matches!(self.tagging, Tagging::On) {
            PageLinks::new(links.iter().map(|l| (l.object, l.outer)), members, places, first_members)
        } else {
            PageLinks::default()
        };
        (links, more)
    }

    /// `n` is drawn next: [`PageLinks::open`].
    pub(super) fn open_link(&mut self, n: &Node) -> Around {
        self.linked.open(n, matches!(self.tagging, Tagging::On).then_some(self.tags.len()))
    }

    /// Write the links [`Self::start_links`] gave onto their `page`, once it is drawn, and add the
    /// ones with a place in the structure tree to `tagged`.
    pub(super) fn write_links(
        &mut self,
        page: &mut krilla::page::Page<'_>,
        (links, mut more): (Vec<Link>, bool),
        version: PdfVersion,
        tagged: &mut Vec<TaggedLink>,
    ) {
        let (on_page, most) = if version == PdfVersion::Pdf14 { (MAX_PDF14_LINKS, MAX_PDF14_TAGGED_LINKS) } else { (MAX_LINKS, usize::MAX) };
        let mut tags = std::mem::take(&mut self.linked).finish(self.tags.len()).into_iter();
        let mut written = 0;
        for link in links {
            let tag = tags.next();
            let Some(annotation) = annotation(&link) else { continue };
            if written == on_page {
                more = true;
                break;
            }
            written += 1;
            match tag {
                Some(tag) if tagged.len() < most => {
                    let tag = LinkTag { alternate: link.alternate().to_owned(), ..tag };
                    tagged.push((page.add_tagged_annotation(annotation), tag));
                }
                Some(_) => {
                    self.warn(TOO_MANY_TAGGED_LINKS);
                    page.add_annotation(annotation);
                }
                None => page.add_annotation(annotation),
            }
        }
        if more {
            self.warn(TOO_MANY_LINKS);
        }
    }

    /// The links of the art drawn on a page: each linked object that shows (on a layer that
    /// prints, or any layer when non-printing layers are written; not on a template layer), over
    /// its bounds within the clipping groups it is in and within `area` (document space, the art
    /// drawn), mapped onto the page by `to_page`. A group's link comes before its objects', so an
    /// object's own link lies over it. The linked objects are those of
    /// [`crate::PdfOptions::links_from`] when it is set.
    fn links(&self, area: Rect, to_page: Affine) -> Found {
        let mut found = Found::default();
        let (doc, symbols) = self.links_from.as_ref().map_or((self.doc, &self.symbols), |(doc, symbols)| (*doc, symbols));
        let fonts = self.links_from.as_ref().map(|(doc, _)| &doc.composite_fonts);
        let _fonts = fonts.map(|fonts| vectorcraft_text::FontDb::global().lend_document_composite_fonts(fonts));
        for layer in &doc.layers {
            self.link_node(layer, symbols, to_page, Place { within: area, link: None, copied: None, clipping_path: false }, &mut found);
        }
        found
    }

    /// Adds the links of `n` at `place`, in a document whose symbols' art boxes are `symbols`, to `found`.
    fn link_node(&self, n: &Node, symbols: &SymbolBoxes, to_page: Affine, place: Place, found: &mut Found) {
        let Place { within, mut link, copied, clipping_path } = place;
        if !n.visible || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
            return;
        }
        if let NodeKind::Layer { template, printable, .. } = n.kind
            && (template || !(printable || self.non_printing))
        {
            return;
        }
        let tagged = matches!(self.tagging, Tagging::On);
        let clips = n.clips();
        // Only a link and a clipping group read the box.
        let uri = n.url().filter(|u| opens(u));
        let bounds = (uri.is_some() || clips).then(|| measure(n, symbols)).flatten();
        if let (Some(uri), Some(b)) = (uri, bounds) {
            let shown = b.intersect(within);
            if shown.width() > 0.0 && shown.height() > 0.0 {
                let rect = to_page.transform_rect_bbox(shown);
                if [rect.x0, rect.y0, rect.x1, rect.y1].iter().any(|v| !v.is_finite()) {
                    // Off any page a reader can show: no link.
                } else if found.links.len() < MAX_LINKS {
                    let description = if tagged { description(n) } else { None };
                    let outer = link.replace(found.links.len());
                    found.links.push(Link { object: Drawn::new(n, copied), outer, uri: uri_bytes(uri), description, rect });
                } else {
                    found.more = true;
                }
            }
        }
        let copied = tagged.then(|| copied_place(&mut found.places, n, copied, clipping_path, link.is_some())).flatten();
        let Some(children) = n.children() else { return };
        // What a clipping group holds shows only inside its clipping path's bounds.
        let within = match bounds {
            Some(b) if clips => b.intersect(within),
            None if clips => return,
            _ => within,
        };
        if within.width() <= 0.0 || within.height() <= 0.0 {
            return;
        }
        let passed = link.filter(|_| tagged && n.passes_knockout_through());
        let clip = n.clipping_path_index();
        for (i, child) in children.iter().enumerate() {
            if let Some(place) = copied {
                found.places.known.insert((place, child.id));
            }
            if let Some(link) = passed {
                found.members.entry(Drawn::new(child, copied)).or_insert(link);
                if let Some(place) = copied {
                    found.first_members.entry((found.places.root(place), child.id)).or_insert(link);
                }
            }
            self.link_node(child, symbols, to_page, Place { within, link, copied, clipping_path: clip == Some(i) }, found);
        }
    }
}

/// The visual box of `n`, in a document whose symbols' art boxes are `symbols`, when all its
/// coordinates are finite.
fn measure(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    #[cfg(test)]
    super::MEASURES.with(|m| m.set(m.get() + 1));
    n.visual_bounds_with(symbols).filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()))
}

/// The place that contains the members of `node`, when drawing copies them.
fn copied_place(places: &mut CopiedPlaces, node: &Node, parent: Option<usize>, clipping_path: bool, in_link: bool) -> Option<usize> {
    if let Some(parent) = parent {
        return node.children().map(|_| places.container(parent, node.id));
    }
    let live = matches!(node.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. });
    ((clipping_path || live) && (in_link || has_linked_descendant(node))).then(|| places.source(node))
}

/// Whether any descendant has a URL that opens. Recursion follows the same document depth limit as `link_node`.
fn has_linked_descendant(node: &Node) -> bool {
    node.children().is_some_and(|children| children.iter().any(|child| child.url().is_some_and(opens) || has_linked_descendant(child)))
}

/// `uri` as a PDF URI (ISO 32000-1 §12.6.4.7: 7-bit ASCII): spaces, control characters and
/// non-ASCII bytes percent-encoded (RFC 3986 §2.1), leading and trailing spaces dropped.
pub(crate) fn uri_bytes(uri: &str) -> String {
    let mut out = String::with_capacity(uri.len());
    for b in uri.trim().bytes() {
        if b.is_ascii_graphic() {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The annotation of `link`: a borderless rectangle that opens its URI, with the link's alternate
/// text as its `/Contents`.
fn annotation(link: &Link) -> Option<krilla::annotation::Annotation> {
    let r = link.rect;
    let rect = krilla::geom::Rect::from_ltrb(r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32)?;
    let target = krilla::annotation::Target::Action(krilla::action::LinkAction::new(link.uri.clone()).into());
    Some(krilla::annotation::Annotation::new_link(krilla::annotation::LinkAnnotation::new(rect, target), Some(link.alternate().to_owned())))
}

/// The structure tree of `links`: for each one, a paragraph that holds its `/Link` element, as an
/// inline element stands in a block (ISO 32000-1 §14.8.4.4). [`crate::tags::finish`] adds the type or
/// the alternate text to it. Also what each link holds.
pub(super) fn tree(links: Vec<TaggedLink>) -> (krilla::tagging::TagTree, Vec<LinkTag>) {
    use krilla::tagging::{Tag, TagGroup, TagTree};
    let mut tree = TagTree::new();
    let mut tags = Vec::with_capacity(links.len());
    for (id, tag) in links {
        let link = TagGroup::with_children(Tag::Link, vec![id.into()]);
        tree.push(TagGroup::with_children(Tag::P, vec![link.into()]));
        tags.push(tag);
    }
    (tree, tags)
}

#[cfg(test)]
mod tests {
    use super::{opens, uri_bytes};

    #[test]
    fn only_web_and_mail_urls_become_links() {
        for ok in ["https://example.com/a", "HTTP://example.com", "mailto:someone@example.com", " https://example.com "] {
            assert!(opens(ok), "{ok}");
        }
        for refused in ["javascript:alert(1)", "file:///etc/passwd", "smb://host/share", "ms-settings:", "example.com", ""] {
            assert!(!opens(refused), "{refused}");
        }
    }

    #[test]
    fn uris_are_written_in_ascii() {
        assert_eq!(uri_bytes(" https://example.com/a b "), "https://example.com/a%20b");
        assert_eq!(uri_bytes("https://example.com/café"), "https://example.com/caf%C3%A9");
        assert_eq!(uri_bytes("mailto:a@b.c?subject=x\ny"), "mailto:a@b.c?subject=x%0Ay");
    }
}
