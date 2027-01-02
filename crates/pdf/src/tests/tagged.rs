//! Tagged PDF ([`PdfOptions::tagged`]): a structure tree with a paragraph per type object in
//! reading order, and everything else an artifact.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::text::{Bullet, ParaList, TabAlign, TabStop};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, ColorMode, Document, Effect, FillLayer, InlineArt, Node, NodeId, NodeKind, OpacityMask, RubySpan,
    SliceKind, SliceOptions, StrokeLayer, Symbol, TextKind, TextObject, TextRun,
};

use crate::encrypt::{Lexer, Obj, Tok};
use crate::forms::{Object, objects, resources};
use crate::patch::Xref;
use crate::*;

fn style() -> CharStyle {
    CharStyle { size: 12.0, fill: Paint::solid(Color::BLACK), ..Default::default() }
}

pub(super) fn type_at(y: f64, text: &str) -> Node {
    Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, y), text, style()))))
}

fn rect(x: f64) -> Node {
    let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
    Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0)), Appearance::basic(Paint::solid(red), Paint::None, 0.0))
}

/// A document holding `nodes`, bottom first.
fn doc(nodes: Vec<Node>) -> Document {
    let mut d = Document::new(400.0, 300.0);
    for mut n in nodes {
        n.id = d.alloc_id();
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    d
}

/// The tagged export of `d` with the settings `v`, content streams left readable.
fn tagged(d: &Document, mut v: Value) -> Vec<u8> {
    v["compression"] = json!({"compressText": false});
    let settings: PdfSettings = serde_json::from_value(v).unwrap();
    export(d, &PdfOptions { settings, tagged: true, created: Some(1_700_000_000), ..Default::default() }).unwrap()
}

/// A paragraph of the structure tree.
#[derive(Debug)]
struct Paragraph {
    page: u32,
    /// At least one of its kids is in a form XObject.
    in_form: bool,
    actual: Option<String>,
    places: usize,
    /// The combined content of its marked-content sequences.
    content: String,
}

struct File<'a> {
    pdf: &'a [u8],
    objects: HashMap<u32, Object<'a>>,
}

impl<'a> File<'a> {
    fn new(pdf: &'a [u8]) -> Self {
        let objects = objects(pdf, &Xref::read(pdf).unwrap());
        Self { pdf, objects }
    }

    fn catalog(&self) -> &Obj<'a> {
        &self.objects.values().find(|o| o.dict.name(b"Type") == Some(b"Catalog")).unwrap().dict
    }

    fn refer(&self, o: &Obj<'_>, key: &[u8]) -> u32 {
        let Some(Obj::Ref(n, _)) = o.get(key) else { panic!("no reference {}", String::from_utf8_lossy(key)) };
        *n
    }

    fn content(&self, n: u32) -> String {
        String::from_utf8_lossy(&self.objects[&n].data(self.pdf, u64::MAX).unwrap()).into_owned()
    }

    /// The paragraphs in reading order. Each one's content is in the stream it names, whose
    /// parent tree entry leads back to it.
    fn paragraphs(&self) -> Vec<Paragraph> {
        let catalog = self.catalog();
        assert!(catalog.get(b"MarkInfo").is_some());
        let root = &self.objects[&self.refer(catalog, b"StructTreeRoot")].dict;
        let document = self.refer(root, b"K");
        assert_eq!(self.objects[&document].dict.name(b"S"), Some(&b"Document"[..]));
        let Some(Obj::Array(nums)) = root.get(b"ParentTree").and_then(|t| t.get(b"Nums")) else { panic!("no parent tree") };
        let Some(Obj::Array(kids)) = self.objects[&document].dict.get(b"K") else { panic!("no paragraphs") };
        let paragraph = |kid: &Obj<'_>| {
            let Obj::Ref(number, _) = kid else { panic!("{kid:?}") };
            let p = &self.objects[number].dict;
            assert_eq!((p.name(b"S"), self.refer(p, b"P")), (Some(&b"P"[..]), document));
            let Some(Obj::Array(places)) = p.get(b"K") else { panic!("no content") };
            assert!(!places.is_empty());
            let page = self.refer(p, b"Pg");
            assert_eq!(self.objects[&page].dict.name(b"Type"), Some(&b"Page"[..]));
            let mut in_form = false;
            let mut content = String::new();
            for place in places {
                assert_eq!(place.name(b"Type"), Some(&b"MCR"[..]));
                assert_eq!(self.refer(place, b"Pg"), page);
                let id = place.int(b"MCID").unwrap();
                let (holder, stream) = if place.get(b"Stm").is_some() {
                    in_form = true;
                    let form = self.refer(place, b"Stm");
                    assert_eq!(self.objects[&form].dict.name(b"Subtype"), Some(&b"Form"[..]));
                    (form, form)
                } else {
                    (page, self.refer(&self.objects[&page].dict, b"Contents"))
                };
                let key = self.objects[&holder].dict.int(b"StructParents").unwrap();
                let at = 2 * usize::try_from(key).unwrap();
                let [Obj::Int { value, .. }, Obj::Array(parents)] = &nums[at..at + 2] else { panic!("{nums:?}") };
                assert_eq!(*value, key, "the parent tree entry has the holder's key");
                assert!(matches!(parents[usize::try_from(id).unwrap()], Obj::Ref(n, _) if n == *number));
                let all = self.content(stream);
                let start = format!("/P <</MCID {id}>> BDC\n");
                content.push_str(all.split_once(&start).unwrap().1.split_once("\nEMC\n").unwrap().0);
                content.push('\n');
            }
            Paragraph { page, in_form, actual: string(p, b"ActualText"), places: places.len(), content }
        };
        kids.iter().map(paragraph).collect()
    }

    /// The structure tree of a file with links, each element of the document as text: its role, its
    /// alternate text, and its kids: elements, the type whose `/ActualText` it has (`"Type"`) or
    /// `type`, and the address of each link annotation. Every element, content and annotation is
    /// named by its parent, and the parent tree leads back from the last two.
    fn tree(&self) -> Vec<String> {
        let root = self.refer(self.catalog(), b"StructTreeRoot");
        let dict = &self.objects[&root].dict;
        let parent_tree = dict.get(b"ParentTree").unwrap();
        let nodes = match parent_tree.get(b"Kids") {
            Some(Obj::Array(nodes)) => nodes.iter().map(|o| if let Obj::Ref(n, _) = o { &self.objects[n].dict } else { panic!("{o:?}") }).collect(),
            _ => vec![parent_tree],
        };
        let mut parents = HashMap::new();
        for node in nodes {
            let Some(Obj::Array(nums)) = node.get(b"Nums") else { panic!("no parents") };
            let start = i64::try_from(parents.len()).unwrap();
            for (key, pair) in (start..).zip(nums.chunks(2)) {
                let [Obj::Int { value, .. }, parent] = pair else { panic!("{pair:?}") };
                assert_eq!(*value, key, "the keys in order");
                parents.insert(key, parent);
            }
            if let Some(limits) = node.get(b"Limits") {
                let Obj::Array(limits) = limits else { panic!("{limits:?}") };
                let [Obj::Int { value: first, .. }, Obj::Int { value: last, .. }] = limits[..] else { panic!("{limits:?}") };
                assert_eq!((first, last), (start, i64::try_from(parents.len()).unwrap() - 1));
            }
        }
        assert_eq!(dict.int(b"ParentTreeNextKey"), Some(i64::try_from(parents.len()).unwrap()));
        let Some(Obj::Array(kids)) = dict.get(b"K") else { panic!("no document element") };
        let [Obj::Ref(document, _)] = kids[..] else { panic!("{kids:?}") };
        let Some(Obj::Array(kids)) = self.objects[&document].dict.get(b"K") else { panic!("no elements") };
        kids.iter().map(|kid| self.element(kid, document, &parents)).collect()
    }

    fn element(&self, kid: &Obj<'_>, parent: u32, parents: &HashMap<i64, &Obj<'_>>) -> String {
        let Obj::Ref(number, _) = kid else { panic!("{kid:?}") };
        let element = &self.objects[number].dict;
        assert_eq!(self.refer(element, b"P"), parent);
        let mut out = String::from_utf8(element.name(b"S").unwrap().to_vec()).unwrap();
        out.extend(string(element, b"Alt").map(|alt| format!(" ({alt})")));
        // The element has it once, however many marked contents it names.
        let mut actual = string(element, b"ActualText").map(|t| format!("{t:?}"));
        let spelled_out = actual.is_some();
        let mut contents = HashSet::new();
        let Some(Obj::Array(kids)) = element.get(b"K") else { panic!("no kids") };
        let kids: Vec<String> = kids
            .iter()
            .filter_map(|kid| match kid.name(b"Type") {
                None => Some(self.element(kid, *number, parents)),
                Some(b"MCR") => {
                    assert!(contents.insert(self.check_type(kid, *number, parents)), "the element names each content once: {kid:?}");
                    if spelled_out { actual.take() } else { Some("type".into()) }
                }
                Some(b"OBJR") => {
                    let link = self.refer(kid, b"Obj");
                    let annotation = &self.objects[&link].dict;
                    assert!(matches!(parents[&annotation.int(b"StructParent").unwrap()], Obj::Ref(n, _) if n == number));
                    let Some(Obj::Array(on_page)) = self.objects[&self.refer(kid, b"Pg")].dict.get(b"Annots") else { panic!("no annotations") };
                    assert!(on_page.iter().any(|o| matches!(o, Obj::Ref(n, _) if *n == link)));
                    Some(string(annotation.get(b"A").unwrap(), b"URI").unwrap())
                }
                _ => panic!("{kid:?}"),
            })
            .collect();
        format!("{out}[{}]", kids.join(" "))
    }

    /// Check that `content` is marked content whose parent tree entry is the element `number`, and give
    /// its stream and `/MCID`.
    fn check_type(&self, content: &Obj<'_>, number: u32, parents: &HashMap<i64, &Obj<'_>>) -> (u32, i64) {
        let id = content.int(b"MCID").unwrap();
        let (holder, stream) = if content.get(b"Stm").is_some() {
            let form = self.refer(content, b"Stm");
            (form, form)
        } else {
            let page = self.refer(content, b"Pg");
            (page, self.refer(&self.objects[&page].dict, b"Contents"))
        };
        assert!(self.content(stream).contains(&format!("/P <</MCID {id}>> BDC\n")));
        let Obj::Array(elements) = parents[&self.objects[&holder].dict.int(b"StructParents").unwrap()] else { panic!("no parents") };
        assert!(matches!(elements[usize::try_from(id).unwrap()], Obj::Ref(n, _) if n == number));
        (stream, id)
    }

    /// Check what the pages draw: every painting operator is in a paragraph or an artifact, the
    /// two don't nest, marked content ends in the stream it starts in and no mark is left.
    fn check_content(&self) {
        for page in self.objects.values().filter(|o| o.dict.name(b"Type") == Some(b"Page")) {
            self.check_stream(page, self.refer(&page.dict, b"Contents"), false);
        }
        for o in self.objects.values().filter(|o| o.dict.name(b"Subtype") == Some(b"Form") || o.dict.int(b"PatternType") == Some(1)) {
            let content = String::from_utf8_lossy(&o.data(self.pdf, u64::MAX).unwrap()).into_owned();
            assert!(!content.contains("-32100") && !content.contains("-32099"), "{content}");
        }
    }

    fn check_stream(&self, holder: &Object<'_>, stream: u32, inside: bool) {
        let content = self.content(stream);
        assert!(!content.contains("-32100") && !content.contains("-32099"), "{content}");
        let mut lx = Lexer::at(content.as_bytes(), 0);
        // Whether each open sequence is a paragraph or an artifact.
        let (mut open, mut names, mut text) = (vec![], vec![], false);
        while let Some((tok, ..)) = lx.next() {
            let word = match tok {
                Tok::Name(n) => {
                    names.push(n);
                    continue;
                }
                Tok::Word(w) if w[0].is_ascii_alphabetic() || matches!(w, b"'" | b"\"") => w,
                _ => continue,
            };
            let tags = usize::from(inside) + open.iter().filter(|tag| **tag).count();
            assert!(tags <= 1, "nested: {content}");
            match word {
                b"BT" | b"ET" => text = word == b"BT",
                b"BDC" | b"BMC" => open.push(matches!(names.first(), Some(&b"P") | Some(&b"Artifact"))),
                b"EMC" => assert!(open.pop().is_some(), "{content}"),
                b"Do" => {
                    let forms = resources(&self.objects, holder).and_then(|r| r.get(b"XObject")).unwrap();
                    let Some(Obj::Ref(form, _)) = forms.get(names[0]) else { panic!("{content}") };
                    if self.objects[form].dict.name(b"Subtype") == Some(b"Form") {
                        self.check_stream(&self.objects[form], *form, tags == 1);
                    } else {
                        assert_eq!(tags, 1, "an untagged image: {content}");
                    }
                }
                b"S" | b"s" | b"f" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"sh" | b"Tj" | b"TJ" => assert_eq!(tags, 1, "untagged: {content}"),
                _ => {}
            }
            names.clear();
        }
        assert!(open.is_empty() && !text, "{content}");
    }
}

impl File<'_> {
    /// Append the characters that `stream`, the content of `holder`, shows to `out`: the Unicode text of
    /// each string in its font, or the replacement text of the span around it.
    fn read_stream(&self, holder: &Object<'_>, stream: u32, out: &mut String) {
        let content = self.objects[&stream].data(self.pdf, u64::MAX).unwrap();
        let resource = |kind: &[u8], name: &[u8]| {
            let Some(Obj::Ref(n, _)) = resources(&self.objects, holder).and_then(|r| r.get(kind)).and_then(|all| all.get(name)) else {
                panic!("no resource {}", String::from_utf8_lossy(name))
            };
            *n
        };
        let mut lx = Lexer::at(&content, 0);
        let (mut operands, mut font) = (vec![], None);
        // Whether each open sequence has a replacement text.
        let mut replaced: Vec<bool> = vec![];
        while let Some((tok, ..)) = lx.next() {
            let Tok::Word(word) = tok else {
                operands.push(tok);
                continue;
            };
            let name = operands.iter().find_map(|o| if let Tok::Name(n) = o { Some(*n) } else { None });
            let strings = || operands.iter().filter_map(|o| if let Tok::Str(s) = o { Some(s.as_slice()) } else { None });
            let hidden = replaced.contains(&true);
            match word {
                b"Tf" => font = Some(self.characters(resource(b"Font", name.unwrap()))),
                b"Tj" | b"TJ" if !hidden => {
                    let (width, characters) = font.as_ref().unwrap();
                    strings().flat_map(|s| s.chunks(*width)).for_each(|code| out.push_str(&characters[code]));
                }
                b"BMC" => replaced.push(false),
                b"BDC" => {
                    let replacement = operands.iter().any(|o| matches!(o, Tok::Name(b"ActualText")));
                    if replacement && !hidden {
                        out.push_str(&crate::import_scan::text_string(strings().next().unwrap()));
                    }
                    replaced.push(replacement);
                }
                b"EMC" => assert!(replaced.pop().is_some(), "an end without a start"),
                b"Do" => {
                    let form = resource(b"XObject", name.unwrap());
                    if self.objects[&form].dict.name(b"Subtype") == Some(b"Form") {
                        self.read_stream(&self.objects[&form], form, out);
                    }
                }
                _ if !word[0].is_ascii_alphabetic() => continue,
                _ => {}
            }
            operands.clear();
        }
    }

    /// The bytes per code of font `font`, and the characters its `/ToUnicode` map gives each code.
    fn characters(&self, font: u32) -> (usize, HashMap<Vec<u8>, String>) {
        let dict = &self.objects[&font].dict;
        let width = if dict.name(b"Subtype") == Some(b"Type0") { 2 } else { 1 };
        let map = self.objects[&self.refer(dict, b"ToUnicode")].data(self.pdf, u64::MAX).unwrap();
        let mut lx = Lexer::at(&map, 0);
        let (mut characters, mut strings) = (HashMap::new(), vec![]);
        while let Some((tok, ..)) = lx.next() {
            match tok {
                Tok::Str(s) => strings.push(s),
                Tok::Word(b"beginbfchar") => strings.clear(),
                Tok::Word(b"endbfchar") => {
                    for pair in strings.chunks(2) {
                        let units: Vec<u16> = pair[1].chunks(2).map(|u| u16::from_be_bytes([u[0], u[1]])).collect();
                        characters.insert(pair[0].clone(), String::from_utf16(&units).unwrap());
                    }
                }
                _ => {}
            }
        }
        (width, characters)
    }
}

/// What a reader gets that takes the characters of the page of `pdf` in the order of its content.
fn in_content_order(pdf: &[u8]) -> String {
    let file = File::new(pdf);
    let page = file.objects.values().find(|o| o.dict.name(b"Type") == Some(b"Page")).unwrap();
    let mut out = String::new();
    file.read_stream(page, file.refer(&page.dict, b"Contents"), &mut out);
    out
}

/// The text string at `key` of the dictionary `dict`.
fn string(dict: &Obj<'_>, key: &[u8]) -> Option<String> {
    let text = dict.get(key)?;
    let Obj::Str { bytes, .. } = text else { panic!("{text:?}") };
    Some(match bytes.strip_prefix(b"\xFE\xFF") {
        Some(units) => String::from_utf16(&units.chunks(2).map(|u| u16::from_be_bytes([u[0], u[1]])).collect::<Vec<_>>()).unwrap(),
        None => String::from_utf8(bytes.clone()).unwrap(),
    })
}

/// `n` with the id `id` and a URL that ends in `page`.
fn linked(mut n: Node, id: u64, page: &str) -> Node {
    n.id = NodeId(id);
    n.edit_attrs(|a| a.url = format!("https://example.com/{page}"));
    n
}

/// A Transform effect that moves the art it is on 50 pt to the right.
fn transform_effect() -> Effect {
    Effect { id: "distort.transform".into(), params: json!({"moveH": 50.0}), visible: true }
}

/// The structure tree ([`File::tree`]) of the tagged export of `d` with outlined type, whose
/// characters name it, and the settings `v`. Its content is checked.
pub(super) fn link_tree(d: &Document, mut v: Value) -> Vec<String> {
    v["advanced"] = json!({"outlineText": true});
    let pdf = tagged(d, v);
    let file = File::new(&pdf);
    file.check_content();
    file.tree()
}

/// The paragraphs of `pdf`, its content checked.
fn read(pdf: &[u8]) -> Vec<Paragraph> {
    let file = File::new(pdf);
    file.check_content();
    file.paragraphs()
}

/// The type of an import of `pdf`.
fn imported(pdf: &[u8]) -> Vec<String> {
    let opts = ImportOptions { text_as: TextAs::Text, ..Default::default() };
    let mut out = vec![];
    import_with_report(pdf, &opts).unwrap().document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push(t.plain_text());
        }
    });
    out
}

#[test]
fn a_file_is_tagged_only_when_asked() {
    let mut art = linked(rect(10.0), 0, "art");
    art.extras_mut().slice = Some(Box::new(SliceOptions { alt: "Our shop".into(), ..Default::default() }));
    let d = doc(vec![linked(type_at(60.0, "Hello"), 0, "type"), art]);
    let bytes = export(&d, &PdfOptions { created: Some(0), ..PdfOptions::uncompressed() }).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    for tag in ["/StructTreeRoot", "/MarkInfo", "/StructParent", "/MCID", "/Artifact", "-32100", "-32099", "Our shop"] {
        assert!(!text.contains(tag), "{tag}");
    }
    assert_eq!(text.matches("/URI(").count() + text.matches("/URI (").count(), 2);
}

#[test]
fn a_link_is_in_the_tree_with_its_annotation_and_its_type() {
    let (text, art) = (linked(type_at(100.0, "Type"), 0, "type"), linked(rect(10.0), 0, "art"));
    let d = doc(vec![type_at(60.0, "Below"), text, art, rect(50.0), type_at(140.0, "Above")]);
    for settings in [
        json!({}),
        json!({"createLayers": true, "compatibility": "1.5"}),
        json!({"compatibility": "1.4"}),
        json!({"compatibility": "2.0"}),
        json!({"standard": "pdfA2b", "compatibility": "1.6"}),
    ] {
        let tree = [
            r#"P["Below"]"#,
            r#"P[Link[Span["Type"] https://example.com/type]]"#,
            "P[Link (https://example.com/art)[https://example.com/art]]",
            r#"P["Above"]"#,
        ];
        assert_eq!(link_tree(&d, settings.clone()), tree, "{settings}");
    }
}

/// The export doesn't draw the linked objects of another document ([`PdfOptions::links_from`]), so each
/// link stands in the tree after the type drawn, with its address as its alternate text.
#[test]
fn the_links_of_another_document_are_in_the_tree_with_their_addresses() {
    let (text, art) = (linked(type_at(100.0, "Type"), 0, "type"), linked(rect(10.0), 0, "art"));
    let from = doc(vec![type_at(60.0, "Below"), text, art]);
    let mut flat = from.clone();
    flat.edit_nodes_where(|n| n.url().is_some(), |n| n.extras_mut().attrs = None);
    let settings: PdfSettings = serde_json::from_value(json!({"advanced": {"outlineText": true}, "compression": {"compressText": false}})).unwrap();
    let opts = PdfOptions { settings, tagged: true, created: Some(1_700_000_000), links_from: Some(from), ..Default::default() };
    let pdf = export(&flat, &opts).unwrap();
    let file = File::new(&pdf);
    file.check_content();
    let link = |page: &str| format!("P[Link (https://example.com/{page})[https://example.com/{page}]]");
    assert_eq!(file.tree(), [r#"P["Below"]"#.to_owned(), r#"P["Type"]"#.to_owned(), link("type"), link("art")]);
}

#[test]
fn linked_type_is_marked_as_text_in_its_link() {
    let d = doc(vec![linked(type_at(60.0, "Linked"), 0, "type")]);
    let pdf = tagged(&d, json!({}));
    let file = File::new(&pdf);
    file.check_content();
    assert_eq!(file.tree(), ["P[Link[Span[type] https://example.com/type]]"]);
    assert_eq!(imported(&pdf), ["Linked"]);
}

#[test]
fn a_link_has_the_description_of_its_object_or_its_address() {
    let art = |x, kind, alt: &str| {
        let mut n = linked(rect(x), 0, "art");
        n.extras_mut().slice = Some(Box::new(SliceOptions { kind, alt: alt.into(), ..Default::default() }));
        n
    };
    let d = doc(vec![
        art(10.0, SliceKind::Image, "Our shop"),
        art(50.0, SliceKind::Image, " "),
        art(90.0, SliceKind::NoImage, "Cell"),
        art(130.0, SliceKind::Image, &"界".repeat(16_383)),
    ]);
    let address = "https://example.com/art";
    let link = |alt: &str| format!("P[Link ({alt})[{address}]]");
    assert_eq!(link_tree(&d, json!({})), [link("Our shop"), link(address), link(address), link(address)]);
    let pdf = tagged(&d, json!({}));
    let file = File::new(&pdf);
    let links = file.objects.values().filter(|o| o.dict.name(b"Subtype") == Some(b"Link"));
    let mut contents: Vec<_> = links.map(|o| string(&o.dict, b"Contents").unwrap()).collect();
    contents.sort_unstable();
    assert_eq!(contents, ["Our shop", address, address, address]);
}

/// Type is in the innermost link around it, and each annotation has its own element.
#[test]
fn two_links_over_one_object_are_two_elements() {
    let inner = Arc::new(linked(type_at(100.0, "Two"), 101, "inner"));
    for (opacity, settings) in [(1.0, json!({})), (0.5, json!({})), (0.5, json!({"createLayers": true}))] {
        let members = vec![Arc::new(type_at(60.0, "One")), inner.clone(), Arc::new(type_at(140.0, "Three"))];
        let mut group = linked(Node::group(NodeId(0), members), 0, "outer");
        group.opacity = opacity;
        let tree =
            [r#"P[Link[Span["One"] Span["Three"] https://example.com/outer]]"#, r#"P[Link[Span["Two"] https://example.com/inner]]"#, r#"P["Next"]"#];
        assert_eq!(link_tree(&doc(vec![group, type_at(180.0, "Next")]), settings), tree, "opacity {opacity}");
    }
    let group = linked(Node::group(NodeId(0), vec![inner]), 0, "outer");
    let tree =
        [r#"P["Below"]"#, "P[Link (https://example.com/outer)[https://example.com/outer]]", r#"P[Link[Span["Two"] https://example.com/inner]]"#];
    assert_eq!(link_tree(&doc(vec![type_at(180.0, "Below"), group]), json!({})), tree, "no type of its own");
}

/// The members of a plain group in a knockout group are drawn as members of the knockout group.
#[test]
fn links_of_plain_groups_in_a_knockout_group_hold_their_type() {
    let member = |y, text, id| {
        let mut n = type_at(y, text);
        n.id = NodeId(id);
        Arc::new(n)
    };
    let inner = linked(Node::group(NodeId(0), vec![member(100.0, "Two", 102)]), 101, "inner");
    let outer = linked(Node::group(NodeId(0), vec![Arc::new(inner)]), 100, "outer");
    let mut knockout = Node::group(NodeId(0), vec![member(60.0, "One", 103), Arc::new(outer), member(140.0, "Three", 104)]);
    knockout.knockout = vectorcraft_doc::Knockout::On;
    let tree = [
        r#"P["One"]"#,
        "P[Link (https://example.com/outer)[https://example.com/outer]]",
        r#"P[Link[Span["Two"] https://example.com/inner]]"#,
        r#"P["Three"]"#,
    ];
    assert_eq!(link_tree(&doc(vec![knockout]), json!({})), tree);
}

#[test]
fn the_link_of_an_unpainted_clipping_path_stands_before_its_art() {
    let mut clip = linked(rect(10.0), 100, "clip");
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(type_at(30.0, "Clipped"))]);
    group.set_clips(true);
    let tree = [r#"P["Below"]"#, "P[Link (https://example.com/clip)[https://example.com/clip]]", r#"P["Clipped"]"#, r#"P["Above"]"#];
    assert_eq!(link_tree(&doc(vec![type_at(100.0, "Below"), group, type_at(140.0, "Above")]), json!({})), tree);
}

/// The mask of the type below is drawn before it and holds a copy of the link above it.
#[test]
fn a_link_copied_into_a_knockout_mask_stands_where_it_is_painted() {
    let mut upper = linked(rect(10.0), 100, "art");
    upper.opacity = 0.5;
    let mut group = Node::group(NodeId(0), vec![Arc::new(type_at(30.0, "Lower")), Arc::new(upper)]);
    group.knockout = vectorcraft_doc::Knockout::On;
    let d = doc(vec![group]);
    assert!(String::from_utf8_lossy(&tagged(&d, json!({}))).contains("/SMask"));
    assert_eq!(link_tree(&d, json!({})), [r#"P["Lower"]"#, "P[Link (https://example.com/art)[https://example.com/art]]"]);
}

/// Type that paints nothing isn't read, so the link over it has an alternate text.
#[test]
fn a_link_whose_type_paints_nothing_has_its_address() {
    let hidden = CharStyle { fill: Paint::None, ..style() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Hidden", hidden))));
    let d = doc(vec![linked(Node::group(NodeId(0), vec![Arc::new(rect(10.0)), Arc::new(text)]), 0, "group")]);
    assert_eq!(link_tree(&d, json!({})), ["P[Link (https://example.com/group)[https://example.com/group]]"]);
}

/// The art of a symbol isn't an object of the page, though it can have the id of one.
#[test]
fn type_in_a_linked_symbol_instance_is_in_its_link() {
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let mut d = doc(vec![linked(rect(300.0), 0, "art"), linked(instance, 0, "instance")]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(linked(type_at(60.0, "Inner"), id.0, "symbol")) });
    let tree = ["P[Link (https://example.com/art)[https://example.com/art]]", r#"P[Link[Span["Inner"] https://example.com/instance]]"#];
    assert_eq!(link_tree(&d, json!({})), tree);
}

/// The export places the art of a symbol that has geometry effects in it, with the ids of the
/// symbol's art in each instance: each one has a link of its own.
#[test]
fn each_instance_of_a_symbol_has_the_links_of_its_art() {
    let mut moved = rect(100.0);
    moved.id = NodeId(202);
    moved.appearance.effects.push(transform_effect());
    let text = linked(type_at(60.0, "Inner"), 201, "type");
    let art = Node::group(NodeId(200), vec![Arc::new(text), Arc::new(moved)]);
    let instance = |y| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((0.0, y)) });
    let mut d = doc(vec![instance(0.0), type_at(100.0, "Between"), instance(80.0)]);
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
    let link = r#"P[Link[Span["Inner"] https://example.com/type]]"#;
    assert_eq!(link_tree(&d, json!({})), [link, r#"P["Between"]"#, link]);
}

/// A linked instance drawn as the art its own effects make, or as the symbol's art with the effects
/// in it, keeps the description of its image.
#[test]
fn a_linked_instance_with_effects_keeps_its_description() {
    let mut moved = rect(10.0);
    moved.appearance.effects.push(transform_effect());
    let instance = |symbol: &str, alt: &str| {
        let kind = NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY };
        let mut n = linked(Node::new(NodeId(0), kind), 0, "mark");
        n.extras_mut().slice = Some(Box::new(SliceOptions { alt: alt.into(), ..Default::default() }));
        n
    };
    let mut own = instance("Plain", "Own effect");
    own.appearance.effects.push(transform_effect());
    let mut d = doc(vec![own, instance("Moved", "Effect in the art")]);
    for (name, art) in [("Plain", rect(10.0)), ("Moved", moved)] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    let tree = ["P[Link (Own effect)[https://example.com/mark]]", "P[Link (Effect in the art)[https://example.com/mark]]"];
    assert_eq!(link_tree(&d, json!({})), tree);
}

/// The type of a clipping path is in its link, and the art it clips is not.
#[test]
fn a_linked_clipping_path_holds_its_own_type() {
    let mut clip = linked(type_at(30.0, "Clip"), 100, "clip");
    let NodeKind::Text(t) = &mut clip.kind else { panic!("type") };
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::BLACK), 1.0);
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(type_at(30.0, "Clipped"))]);
    group.set_clips(true);
    let tree = [r#"P[Link[Span["Clip"] https://example.com/clip]]"#, r#"P["Clipped"]"#];
    assert_eq!(link_tree(&doc(vec![group]), json!({})), tree);
}

#[test]
fn a_compound_path_component_link_is_read_where_the_compound_is_drawn() {
    let piece = linked(rect(10.0), 101, "piece");
    let appearance = piece.appearance.clone();
    let mut compound = Node::new(NodeId(0), NodeKind::Compound { children: vec![Arc::new(piece)], rule: craft_geom::FillRule::NonZero });
    compound.appearance = appearance;
    let d = doc(vec![type_at(60.0, "Below"), compound, type_at(90.0, "Above")]);
    let tree = [r#"P["Below"]"#, "P[Link (https://example.com/piece)[https://example.com/piece]]", r#"P["Above"]"#];
    assert_eq!(link_tree(&d, json!({})), tree);
}

#[test]
fn a_component_link_in_an_unpainted_compound_clip_is_read_before_the_clipped_type() {
    let piece = linked(rect(10.0), 101, "piece");
    let mut clip = Node::new(NodeId(100), NodeKind::Compound { children: vec![Arc::new(piece)], rule: craft_geom::FillRule::NonZero });
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(type_at(30.0, "Clipped"))]);
    group.set_clips(true);
    let d = doc(vec![type_at(60.0, "Below"), group, type_at(90.0, "Above")]);
    let tree = [r#"P["Below"]"#, "P[Link (https://example.com/piece)[https://example.com/piece]]", r#"P["Clipped"]"#, r#"P["Above"]"#];
    assert_eq!(link_tree(&d, json!({})), tree);
}

#[test]
fn a_linked_clipping_path_piece_is_read_before_the_clipped_type() {
    let piece = linked(rect(10.0), 101, "piece");
    let mut clip = Node::group(NodeId(100), vec![Arc::new(piece)]);
    clip.extras_mut().clip_pieces = true;
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(type_at(30.0, "Clipped"))]);
    group.set_clips(true);
    let d = doc(vec![type_at(60.0, "Below"), group, type_at(90.0, "Above")]);
    let tree = [r#"P["Below"]"#, "P[Link (https://example.com/piece)[https://example.com/piece]]", r#"P["Clipped"]"#, r#"P["Above"]"#];
    assert_eq!(link_tree(&d, json!({})), tree);
}

#[test]
fn links_are_read_with_the_type_of_their_page() {
    let mut d = doc(vec![linked(type_at(60.0, "First"), 0, "first")]);
    let mut second = d.artboards[0].clone();
    second.id = 2;
    second.rect = Rect::new(500.0, 0.0, 900.0, 300.0);
    d.artboards.push(second);
    for mut n in [linked(rect(10.0), 0, "art"), type_at(60.0, "Second")] {
        n.transform(Affine::translate((500.0, 0.0)), true);
        n.id = d.alloc_id();
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    let tree =
        [r#"P[Link[Span["First"] https://example.com/first]]"#, "P[Link (https://example.com/art)[https://example.com/art]]", r#"P["Second"]"#];
    assert_eq!(link_tree(&d, json!({})), tree);
}

/// PDF/X files have no links: their tree is the one of a file without them.
#[test]
fn a_file_without_links_has_only_paragraphs() {
    let d = doc(vec![linked(type_at(60.0, "Type"), 0, "type"), linked(rect(10.0), 0, "art")]);
    let pdf = tagged(&d, json!({"standard": "pdfX4", "compatibility": "1.6"}));
    assert_eq!(read(&pdf).len(), 1);
    assert!(!String::from_utf8_lossy(&pdf).contains("/Link"));
}

/// A longer parent tree is refused by the writer of a PDF 1.4 file.
#[test]
fn links_past_what_a_pdf_14_tree_holds_stay_clickable() {
    let art = (0..4096u32).map(|i| Arc::new(linked(rect(f64::from(i % 300)), 1000 + u64::from(i), "art"))).collect();
    let d = doc(vec![Node::group(NodeId(0), art), type_at(60.0, "Type")]);
    let settings = |compatibility: &str| serde_json::from_value(json!({"compatibility": compatibility})).unwrap();
    for (compatibility, in_tree) in [("1.4", 4095), ("1.7", 4096)] {
        let opts = PdfOptions { settings: settings(compatibility), tagged: true, created: Some(0), ..Default::default() };
        let report = export_with_report(&d, &opts).unwrap();
        let file = File::new(&report.bytes);
        let links: Vec<_> = file.objects.values().filter(|o| o.dict.name(b"Subtype") == Some(b"Link")).collect();
        assert_eq!(links.len(), 4096, "{compatibility}");
        assert_eq!(links.iter().filter(|o| o.dict.int(b"StructParent").is_some()).count(), in_tree, "{compatibility}");
        assert_eq!(file.tree().len(), in_tree + 1, "{compatibility}: the links and the type");
        // The type's entry has no room in the array of the links.
        let kids = |n: u32| file.objects[&n].dict.get(b"ParentTree").and_then(|t| t.get(b"Kids"));
        assert!(matches!(kids(file.refer(file.catalog(), b"StructTreeRoot")), Some(Obj::Array(nodes)) if nodes.len() == 2), "{compatibility}");
        let warnings = report.warnings.iter().filter(|w| *w == crate::export::TOO_MANY_TAGGED_LINKS).count();
        assert_eq!(warnings, usize::from(in_tree < 4096), "{compatibility}");
    }
}

#[test]
fn type_is_a_paragraph_in_stacking_order_and_the_rest_is_an_artifact() {
    let d = doc(vec![type_at(200.0, "Lower"), rect(10.0), type_at(60.0, "Upper"), rect(50.0)]);
    let pdf = tagged(&d, json!({}));
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.len(), 2);
    for p in &paragraphs {
        assert!(p.content.contains("TJ") && !p.in_form && p.actual.is_none(), "{p:?}");
    }
    let file = File::new(&pdf);
    let contents = file.refer(&file.objects[&paragraphs[0].page].dict, b"Contents");
    assert_eq!(file.content(contents).matches("/Artifact BMC").count(), 2, "one for each rectangle");
    assert_eq!(imported(&pdf), ["Lower", "Upper"]);
    let paragraphs = read(&tagged(&d, json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Lower"), Some("Upper")]);
}

#[test]
fn mixed_direction_text_has_actual_text() {
    let Some(face) = super::hebrew_face() else {
        eprintln!("SKIPPED: mixed_direction_text_has_actual_text; no font covers Hebrew");
        return;
    };
    let text = "Latin שלום end";
    let t = TextObject::point(Point::new(20.0, 60.0), text, CharStyle { font_family: face.family.clone(), ..style() });
    let pdf = tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    assert!(p.content.contains("TJ"), "{p:?}");
    assert_eq!(p.actual.as_deref(), Some(text));
}

#[test]
fn mixed_direction_text_starting_before_a_path_has_actual_text() {
    let db = vectorcraft_text::FontDb::global();
    let Some(face) = super::hebrew_face() else {
        eprintln!("SKIPPED: mixed_direction_text_starting_before_a_path_has_actual_text; no font covers Hebrew");
        return;
    };
    let text = "Latin שלום end";
    let mut t = TextObject::point(Point::ZERO, text, CharStyle { font_family: face.family.clone(), ..style() });
    let mut line = kurbo::BezPath::new();
    line.move_to((20.0, 150.0));
    line.line_to((380.0, 150.0));
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    let layout = vectorcraft_text::layout(db, &t);
    let last = text.find('ם').unwrap();
    let at = layout.glyphs.iter().position(|g| g.byte == last).unwrap();
    let lead: f64 = layout.glyphs.iter().take(at + 1).map(|g| g.advance).sum();
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: -lead / 360.0, end: None };
    let layout = vectorcraft_text::layout(db, &t);
    assert!(layout.glyphs.iter().any(|g| g.byte == last && g.off_path));
    assert!(layout.glyphs.iter().any(|g| g.byte < last && !g.off_path));
    assert!(layout.glyphs.iter().any(|g| g.byte > last && !g.off_path));
    let pdf = tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    assert!(p.content.contains("TJ"), "{p:?}");
    assert_eq!(p.actual.as_deref(), Some("שלו end"));
}

/// The craft-fonts face of Noto Sans Arabic; `None` when it isn't in a build that may lack it.
fn arabic() -> Option<String> {
    let bundled = vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.family == "Noto Sans Arabic" && f.style == "Regular");
    let face = vectorcraft_text::FontDb::global().face("Noto Sans Arabic", "Regular").filter(|f| bundled && f.family == "Noto Sans Arabic");
    if face.is_none() {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Noto Sans Arabic is required");
    }
    face.map(|f| f.family.clone())
}

#[test]
fn a_mark_painted_apart_from_its_letter_is_read_once() {
    let Some(family) = arabic() else {
        eprintln!("SKIPPED: a mark painted apart from its letter needs Noto Sans Arabic");
        return;
    };
    let st = CharStyle { font_family: family, size: 24.0, ..style() };
    let mut t = TextObject::point(Point::new(60.0, 60.0), "\u{628}", st.clone());
    t.runs.push(TextRun::new("\u{64E}", CharStyle { fill: Paint::solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), ..st }));
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!(layout.glyphs.windows(2).any(|g| g[0].byte == g[1].byte && g[0].run != g[1].run), "the letter and its mark share a cluster");
    let paragraphs = read(&tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]), json!({})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("\u{628}\u{64E}")]);
}

#[test]
fn bent_text_on_a_path_has_actual_text() {
    let db = vectorcraft_text::FontDb::global();
    let Some(family) = arabic() else {
        eprintln!("SKIPPED: bent text needs Noto Sans Arabic");
        return;
    };
    let text = "AبB";
    let mut t = TextObject::point(Point::ZERO, text, CharStyle { font_family: family, size: 24.0, ..style() });
    let mut arc = kurbo::BezPath::new();
    arc.move_to((40.0, 200.0));
    arc.curve_to((100.0, 80.0), (260.0, 80.0), (320.0, 200.0));
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&arc), start: 0.0, end: None };
    let layout = vectorcraft_text::layout(db, &t);
    assert!(layout.glyphs.iter().any(|g| !g.off_path && g.bend.is_some()));
    assert!(layout.glyphs.iter().filter(|g| !g.off_path && g.len > 0).map(|g| g.byte).is_sorted());
    let pdf = tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    // Each glyph on the path is placed on its own, so it is shown by `Tj`, with no spacing array.
    assert!(p.content.contains("Tj") && p.content.contains(" Do"), "{p:?}");
    assert_eq!(p.actual.as_deref(), Some(text));
}

#[test]
fn a_document_without_type_has_an_empty_tree() {
    assert!(read(&tagged(&doc(vec![rect(10.0)]), json!({}))).is_empty());
}

#[test]
fn type_in_groups_and_layers_is_tagged_in_its_form() {
    let mut see_through = Node::group(NodeId(0), vec![Arc::new(rect(10.0)), Arc::new(type_at(60.0, "Group"))]);
    see_through.opacity = 0.5;
    let d = doc(vec![rect(60.0), see_through, type_at(100.0, "Plain")]);
    for (settings, plain_in_form) in [(json!({}), false), (json!({"createLayers": true}), true)] {
        let pdf = tagged(&d, settings.clone());
        let places: Vec<bool> = read(&pdf).iter().map(|p| p.in_form).collect();
        assert_eq!(places, [true, plain_in_form], "{settings}");
        assert_eq!(imported(&pdf), ["Group", "Plain"], "{settings}");
    }
}

#[test]
fn a_cmyk_page_group_holds_its_tags() {
    let mut half = type_at(60.0, "Half");
    half.opacity = 0.5;
    let mut d = doc(vec![rect(10.0), half]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    assert_eq!(read(&tagged(&d, json!({}))).len(), 1);
}

#[test]
fn a_filled_and_stroked_type_clip_has_one_paragraph() {
    let mut clip = type_at(30.0, "Clip");
    let NodeKind::Text(t) = &mut clip.kind else { panic!("type") };
    t.runs[0].style.stroke = Paint::solid(Color::BLACK);
    t.runs[0].style.stroke_width = 1.0;
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(rect(10.0))], clip: true });
    let paragraphs = read(&tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Clip")]);
    assert_eq!(paragraphs[0].places, 2);
}

/// The fill of a type clip that a see-through member knocks out is one element of the knockout group,
/// and shares its paragraph with the stroke drawn after the group.
#[test]
fn a_type_clip_whose_fill_is_knocked_out_has_one_paragraph() {
    let mut clip = type_at(30.0, "Clip");
    let NodeKind::Text(t) = &mut clip.kind else { panic!("type") };
    t.runs[0].style.stroke = Paint::solid(Color::BLACK);
    t.runs[0].style.stroke_width = 1.0;
    let member = Node { opacity: 0.5, ..rect(10.0) };
    let mut group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    group.knockout = vectorcraft_doc::Knockout::On;
    let pdf = tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}}));
    assert!(String::from_utf8_lossy(&pdf).replace(' ', "").contains("/Ktrue"));
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Clip")]);
    assert_eq!(paragraphs[0].places, 2);
}

/// Each frame of a painted story that clips is one paragraph, also when it is stroked after the fills of all the frames.
#[test]
fn a_type_clip_of_several_filled_and_stroked_frames_has_a_paragraph_for_each() {
    let frames = [(101, 30.0, "One"), (102, 60.0, "Two")].map(|(id, y, text)| {
        let mut frame = type_at(y, text);
        frame.id = NodeId(id);
        let NodeKind::Text(t) = &mut frame.kind else { panic!("type") };
        t.runs[0].style.stroke = Paint::solid(Color::BLACK);
        t.runs[0].style.stroke_width = 1.0;
        Arc::new(frame)
    });
    let mut clip = Node::group(NodeId(103), frames.to_vec());
    clip.extras_mut().clip_pieces = true;
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(rect(10.0))], clip: true });
    let paragraphs = read(&tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| (p.actual.as_deref(), p.places)).collect::<Vec<_>>(), [(Some("One"), 2), (Some("Two"), 2)]);
}

#[test]
fn a_type_clip_reads_stroke_only_frames_in_group_order() {
    let frames = [(101, 30.0, "Stroked"), (102, 45.0, ""), (103, 60.0, "Filled")].map(|(id, y, text)| {
        let mut frame = type_at(y, text);
        frame.id = NodeId(id);
        let NodeKind::Text(t) = &mut frame.kind else { panic!("type") };
        if id == 101 {
            t.runs[0].style.fill = Paint::None;
            t.runs[0].style.stroke = Paint::solid(Color::BLACK);
            t.runs[0].style.stroke_width = 1.0;
        }
        Arc::new(frame)
    });
    let mut clip = Node::group(NodeId(104), frames.to_vec());
    clip.extras_mut().clip_pieces = true;
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(rect(10.0))], clip: true });
    let paragraphs = read(&tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| (p.actual.as_deref(), p.places)).collect::<Vec<_>>(), [(Some("Stroked"), 1), (Some("Filled"), 1)]);
}

#[test]
fn a_type_clip_whose_passes_both_write_text_is_read_once() {
    let mut clip = type_at(30.0, "Clip");
    clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(rect(10.0))], clip: true });
    let paragraphs = read(&tagged(&doc(vec![group]), json!({})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Clip")]);
}

#[test]
fn a_stroked_type_clip_with_an_empty_fill_has_one_paragraph() {
    let mut clip = type_at(30.0, "  ");
    let NodeKind::Text(t) = &mut clip.kind else { panic!("type") };
    t.runs.push(TextRun::new("Clip", CharStyle { fill: Paint::None, stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..style() }));
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(rect(10.0))], clip: true });
    let paragraphs = read(&tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("  Clip")]);
    assert_eq!(paragraphs[0].places, 1);
}

#[test]
fn type_in_knockout_masks_does_not_add_paragraphs() {
    // Its opacity does not define its knockout shape, so the type below it is drawn through a mask.
    let mut upper = type_at(60.0, "Upper");
    upper.opacity = 0.5;
    let mut group = Node::group(NodeId(0), vec![Arc::new(type_at(60.0, "Lower")), Arc::new(upper)]);
    group.knockout = vectorcraft_doc::Knockout::On;
    let pdf = tagged(&doc(vec![group]), json!({"advanced": {"outlineText": true}}));
    assert!(String::from_utf8_lossy(&pdf).contains("/SMask"));
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Lower"), Some("Upper")]);
}

#[test]
fn type_in_masks_and_patterns_is_not_read() {
    let mut masked = rect(10.0);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(type_at(30.0, "Mask"), true)));
    let mut filled = rect(60.0);
    filled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Words"));
    let mut d = doc(vec![masked, filled, type_at(100.0, "Read")]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Words", vec![Arc::new(rect(10.0)), Arc::new(type_at(30.0, "Tile"))]));
    let pdf = tagged(&d, json!({}));
    assert!(String::from_utf8_lossy(&pdf).matches("TJ").count() >= 3, "the mask, the tile and the page draw text");
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.len(), 1, "{paragraphs:?}");
}

#[test]
fn type_in_large_pattern_tiles_is_an_artifact() {
    let mut filled = rect(10.0);
    filled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Words"));
    let mut d = doc(vec![filled, type_at(100.0, "Read")]);
    let mut pattern = vectorcraft_doc::PatternDef::new("Words", vec![Arc::new(type_at(30.0, "Tile"))]);
    pattern.tile = Rect::new(0.0, 0.0, 2.0e9, 2.0e9);
    d.patterns.push(pattern);
    let pdf = tagged(&d, json!({}));
    let file = File::new(&pdf);
    assert!(!file.objects.values().any(|o| o.dict.int(b"PatternType") == Some(1)));
    assert!(String::from_utf8_lossy(&pdf).matches("TJ").count() >= 2, "the tile and the page draw text");
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.len(), 1, "{paragraphs:?}");
}

#[test]
fn type_in_brush_art_is_an_artifact() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("Words".into());
    let line = Node::path(NodeId(0), shapes::line(Point::new(20.0, 60.0), Point::new(300.0, 60.0)), stroke);
    let mut d = doc(vec![line, type_at(100.0, "Read")]);
    let brush = Brush { name: "Words".into(), kind: BrushKind::Scatter(Scatter { art: type_at(30.0, "Stamp"), ..Default::default() }) };
    vectorcraft_brush::store(&mut d, &[brush]);
    let pdf = tagged(&d, json!({}));
    assert!(String::from_utf8_lossy(&pdf).matches("TJ").count() >= 2, "the brush and the page draw text");
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.len(), 1, "{paragraphs:?}");
}

/// Type in the brush art or the large pattern tiles that paint a type object is written inside its
/// paragraph, which spells out the type object's own characters.
#[test]
fn type_painted_with_art_that_holds_type_spells_only_itself_out() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut brushed = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    brushed.brush = Some("Words".into());
    let tiled = FillLayer::new(vectorcraft_doc::pattern::pattern_paint("Words"));
    for item in [AppearanceItem::Stroke(brushed), AppearanceItem::Fill(tiled)] {
        let mut host = type_at(100.0, "Read");
        host.appearance.items.push(item.clone());
        let mut d = doc(vec![host, type_at(200.0, "Plain")]);
        let brush = Brush { name: "Words".into(), kind: BrushKind::Scatter(Scatter { art: type_at(30.0, "Stamp"), ..Default::default() }) };
        vectorcraft_brush::store(&mut d, &[brush]);
        let mut pattern = vectorcraft_doc::PatternDef::new("Words", vec![Arc::new(type_at(100.0, "Tile"))]);
        pattern.tile = Rect::new(0.0, 0.0, 2.0e9, 2.0e9);
        d.patterns.push(pattern);
        let paragraphs = read(&tagged(&d, json!({})));
        let [host, plain] = &paragraphs[..] else { panic!("two paragraphs: {paragraphs:?}") };
        assert!(host.content.matches("TJ").count() >= 2, "{item:?}: the art and the characters are text: {host:?}");
        assert_eq!((host.actual.as_deref(), plain.actual.as_deref()), (Some("Read"), None), "{item:?}");
    }
}

#[test]
fn type_placed_where_the_page_is_turned_and_moved_is_tagged() {
    let mut d = Document::new(400.0, 300.0);
    d.artboards[0].rect = Rect::new(-5000.0, 7000.0, -4600.0, 7300.0);
    let mut turned = type_at(0.0, "Turned");
    turned.transform(Affine::translate((-4900.0, 7100.0)) * Affine::rotate(0.7) * Affine::scale_non_uniform(0.1, 3.0), true);
    turned.id = d.alloc_id();
    d.insert(d.default_layer(), 0, turned).unwrap();
    assert_eq!(read(&tagged(&d, json!({}))).len(), 1);
}

#[test]
fn text_that_cannot_be_marked_is_reported_once() {
    // This far from the origin, a scaled page's transform and its inverse are 8 units apart.
    let x = 120_005_000.0;
    let mut nodes = vec![type_at(60.0, "First"), type_at(120.0, "Second")];
    for n in &mut nodes {
        n.transform(Affine::translate((x, 0.0)), true);
    }
    let mut d = doc(nodes);
    d.artboards[0].rect = Rect::new(x, 0.0, x + 20_000.0, 300.0);
    let settings = PdfSettings { long_pages_in_points: false, ..Default::default() };
    for tagged in [false, true] {
        let report = export_with_report(&d, &PdfOptions { settings: settings.clone(), tagged, ..Default::default() }).unwrap();
        assert_eq!(report.warnings.iter().filter(|w| w.contains("left out of the structure tree")).count(), usize::from(tagged));
    }
}

#[test]
fn glyphs_too_large_to_write_as_text_have_actual_text() {
    let mut t = TextObject::point(Point::ZERO, "Large", CharStyle { size: 200_000.0, ..style() });
    // Scale the large glyphs down to fit on the page.
    t.xf = Affine::translate((20.0, 60.0)) * Affine::scale(0.0001);
    let d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
    let pdf = tagged(&d, json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    assert_eq!(p.actual.as_deref(), Some("Large"));
    assert!(!p.content.contains("TJ"), "{p:?}");
}

#[test]
fn printers_marks_are_artifacts() {
    let pdf = tagged(&doc(vec![type_at(60.0, "Art")]), json!({"marks": {"trim": true, "pageInfo": true}}));
    assert_eq!(read(&pdf).len(), 1);
}

#[test]
fn type_without_characters_in_the_file_spells_them_out() {
    let outlined = json!({"advanced": {"outlineText": true}});
    let mut list = TextObject::point(Point::new(20.0, 60.0), "One\nTwo \u{4E2D}", style());
    list.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let list = Node::new(NodeId(0), NodeKind::Text(Box::new(list)));
    let paragraphs = read(&tagged(&doc(vec![list]), outlined));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("\u{2022} One\n\u{2022} Two \u{4E2D}")]);
    assert!(!paragraphs[0].content.contains("TJ"));

    // Ruby is drawn with its base text as outlines; the reading isn't part of the text.
    let mut ruby = TextObject::point(Point::new(20.0, 60.0), "Base", style());
    ruby.ruby = vec![RubySpan::new(0, 4, "reading")];
    // Characters with a stroke alone are drawn as outlines too.
    let mut stroked = TextObject::point(Point::new(20.0, 90.0), "Lines", style());
    stroked.runs[0].style.fill = Paint::None;
    stroked.runs[0].style.stroke = Paint::solid(Color::BLACK);
    stroked.runs[0].style.stroke_width = 1.0;
    let nodes = [ruby, stroked].map(|t| Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
    let paragraphs = read(&tagged(&doc(nodes.into()), json!({})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Base"), Some("Lines")]);
}

#[test]
fn characters_with_neither_fill_nor_stroke_are_tagged_as_text() {
    let mut unpainted = TextObject::point(Point::new(20.0, 60.0), "Scanned", style());
    unpainted.runs[0].style.fill = Paint::None;
    let pdf = tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(unpainted)))]), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    assert!(p.actual.is_none() && p.content.contains(" Do"), "{p:?}");
    assert_eq!(imported(&pdf), ["Scanned"]);
}

#[test]
fn color_glyphs_drawn_as_art_have_actual_text() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font, colr_family, colr_font};

    for (font, family) in [(colour_bitmap_font(true), colour_bitmap_family(true)), (colr_font(false), colr_family(false))] {
        vectorcraft_text::FontDb::global().add_font(font.unwrap());
        let text = format!("{COLOUR_CHAR} F");
        for (fill, fill_opacity, actual) in [
            (Paint::solid(Color::BLACK), 1.0, None),
            // A see-through fill doesn't fade the glyphs.
            (Paint::solid(Color::BLACK), 0.5, Some(text.as_str())),
            (Paint::None, 1.0, Some(text.as_str())),
            (vectorcraft_doc::pattern::pattern_paint("Tile"), 1.0, Some(text.as_str())),
        ] {
            let st = CharStyle { font_family: family.into(), fill, fill_opacity, ..style() };
            let t = TextObject::point(Point::new(20.0, 60.0), &text, st);
            let mut d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(rect(10.0))]));
            let pdf = tagged(&d, json!({}));
            let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
            assert_eq!(p.actual.as_deref(), actual, "{family}: {p:?}");
        }
        // They are drawn after the soft mask of a gradient without ink that fades.
        let none = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        for (opacity, actual) in [(1.0, None), (0.0, Some(text.as_str()))] {
            let stops = vec![GradientStop::new(0.0, none), GradientStop { opacity, ..GradientStop::new(1.0, none) }];
            let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            let st = CharStyle { font_family: family.into(), fill, overprint_fill: true, ..style() };
            let t = TextObject::point(Point::new(20.0, 60.0), &text, st);
            let mut d = doc(vec![Node { blend: BlendMode::Multiply, ..Node::new(NodeId(0), NodeKind::Text(Box::new(t))) }]);
            d.color_mode = ColorMode::Cmyk;
            let pdf = tagged(&d, json!({}));
            let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
            assert_eq!(p.actual.as_deref(), actual, "{family}, second stop at {opacity}: {p:?}");
        }
    }
}

/// The character of a bitmap glyph that is another glyph's picture is written after the rest of its
/// run: the paragraph gives the reading order.
#[test]
fn a_mirrored_bitmap_glyph_before_other_text_has_actual_text() {
    use vectorcraft_text::test_fonts::{COLOUR_LARGE, COLOUR_PPEM, SbixRecord, sbix_font, solid_png};
    const FAMILY: &str = "Pdftagged Flip";
    let png = solid_png(COLOUR_PPEM.into(), COLOUR_LARGE);
    let records = [('E', SbixRecord::Png(&png, (0, 0))), ('F', SbixRecord::Named(b"flip", 'E'))];
    vectorcraft_text::FontDb::global().add_font(sbix_font(FAMILY, &[(COLOUR_PPEM, &records)]).unwrap());
    for (text, actual) in [("FG", Some("FG")), ("EG", None)] {
        let st = CharStyle { font_family: FAMILY.into(), ..style() };
        let d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), text, st))))]);
        let paragraphs = read(&tagged(&d, json!({})));
        assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [actual], "{text}");
    }
}

/// The character of a glyph drawn as its outline, its bitmap past the size cap, is in no text: the
/// paragraph spells it out.
#[test]
fn a_glyph_with_a_bitmap_past_the_size_cap_has_actual_text() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_font_as, solid_png};
    const FAMILY: &str = "Pdftagged Oversized";
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font_as(FAMILY, true, &solid_png(1025, COLOUR_LARGE)).unwrap());
    let text = format!("{COLOUR_CHAR}F");
    let st = CharStyle { font_family: FAMILY.into(), ..style() };
    let d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), &text, st))))]);
    let paragraphs = read(&tagged(&d, json!({})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some(text.as_str())]);
}

/// So does one whose glyph has no outline to draw instead. A joiner, which draws nothing whatever its
/// glyph's bitmap is, leaves the paragraph as written, on its own or in the cluster of a letter that shows.
#[test]
fn a_glyph_without_an_outline_and_a_bitmap_past_the_size_cap_has_actual_text() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_font_without_outline, solid_png};
    const FAMILY: &str = "Pdftagged Bare";
    let db = vectorcraft_text::FontDb::global();
    db.add_font(colour_bitmap_font_without_outline(FAMILY, &solid_png(1025, COLOUR_LARGE)).unwrap());
    let spelled = format!("{COLOUR_CHAR}F");
    let joined = format!("{COLOUR_CHAR}\u{200D}F");
    for (text, actual, bare_glyphs) in
        [(spelled.as_str(), Some(spelled.as_str()), 1), (&joined, Some(&joined), 2), ("\u{200D}F", None, 1), ("F\u{200D}", None, 1)]
    {
        let st = CharStyle { font_family: FAMILY.into(), ..style() };
        let t = TextObject::point(Point::new(20.0, 60.0), text, st);
        let glyphs = vectorcraft_text::layout(db, &t).glyphs;
        let bare = glyphs.iter().filter(|g| g.outline.elements().is_empty() && db.has_layers_or_bitmap(g.font_id, g.gid));
        assert_eq!((glyphs.len(), bare.count()), (bare_glyphs + 1, bare_glyphs), "{text:?}: glyphs with a bitmap alone beside F");
        let paragraphs = read(&tagged(&doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]), json!({})));
        assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [actual], "{text:?}");
    }
}

#[test]
fn type_in_an_inline_graphic_belongs_to_the_text_around_it() {
    let mut text = TextObject::point(Point::new(20.0, 60.0), "Before ", style());
    text.runs.push(TextRun::inline(InlineArt::new("Art"), style()));
    text.runs.push(TextRun::new(" after", style()));
    let mut d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(text))), type_at(120.0, "Next")]);
    let mut inner = type_at(10.0, "Inner");
    inner.id = d.alloc_id();
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(inner) });
    // The graphic is drawn after all the text around it: the paragraph gives the reading order.
    for (outlined, next) in [(false, None), (true, Some("Next"))] {
        let paragraphs = read(&tagged(&d, json!({"advanced": {"outlineText": outlined}})));
        assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("Before Inner after"), next]);
    }
}

#[test]
fn both_paint_passes_of_an_inline_clipping_story_contribute_text_once() {
    let mut text = TextObject::point(Point::new(20.0, 60.0), "Before ", style());
    text.runs.push(TextRun::inline(InlineArt::new("Art"), style()));
    text.runs.push(TextRun::new(" after", style()));
    let mut d = doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(text)))]);

    let frames = [(30.0, "Stroked", Paint::None), (60.0, "Filled", style().fill)].map(|(y, text, fill)| {
        let mut frame = type_at(y, text);
        frame.id = d.alloc_id();
        let NodeKind::Text(t) = &mut frame.kind else { panic!("type") };
        t.runs[0].style.fill = fill;
        t.runs[0].style.stroke = Paint::solid(Color::BLACK);
        t.runs[0].style.stroke_width = 1.0;
        Arc::new(frame)
    });
    let mut clip = Node::group(d.alloc_id(), frames.to_vec());
    clip.extras_mut().clip_pieces = true;
    let mut art = rect(10.0);
    art.id = d.alloc_id();
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(group) });

    let paragraphs = read(&tagged(&d, json!({"advanced": {"outlineText": true}})));
    let [outer] = &paragraphs[..] else { panic!("one paragraph") };
    assert_eq!(outer.actual.as_deref(), Some("Before Stroked Filled after"));
}

#[test]
fn each_page_has_its_own_paragraphs() {
    let mut d = doc(vec![type_at(60.0, "First")]);
    let mut second = d.artboards[0].clone();
    second.id = 2;
    second.rect = Rect::new(500.0, 0.0, 900.0, 300.0);
    d.artboards.push(second);
    let mut n = type_at(60.0, "Second");
    n.transform(Affine::translate((500.0, 0.0)), true);
    n.id = d.alloc_id();
    d.insert(d.default_layer(), 0, n).unwrap();
    let pdf = tagged(&d, json!({"advanced": {"outlineText": true}}));
    let paragraphs = read(&pdf);
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref()).collect::<Vec<_>>(), [Some("First"), Some("Second")]);
    let file = File::new(&pdf);
    let pages = &file.objects[&file.refer(file.catalog(), b"Pages")].dict;
    let Some(Obj::Array(kids)) = pages.get(b"Kids") else { panic!("no pages") };
    assert_eq!(kids.len(), 2);
    for (paragraph, kid) in paragraphs.iter().zip(kids) {
        assert!(matches!(kid, Obj::Ref(n, _) if *n == paragraph.page));
    }
}

#[test]
fn threaded_frames_are_read_in_thread_order() {
    let frame = |y: f64, text: &str| {
        let mut t = TextObject::point(Point::ZERO, text, style());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, y, 200.0, y + 40.0)) };
        t.xf = Affine::IDENTITY;
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    // The second frame of the story lies under the first one, with other type between them.
    let mut d = doc(vec![frame(100.0, "Second"), type_at(200.0, "Between"), frame(20.0, "First")]);
    let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    d.text_threads = vec![vec![ids[2], ids[0]]];
    let paragraphs = read(&tagged(&d, json!({"advanced": {"outlineText": true}})));
    assert_eq!(paragraphs.iter().map(|p| p.actual.as_deref().unwrap()).collect::<Vec<_>>(), ["First", "Second", "Between"]);
}

#[test]
fn standards_that_allow_tags_are_written_with_them_and_pdf13_is_refused() {
    let d = doc(vec![rect(10.0), type_at(60.0, "Standard")]);
    for standard in ["pdfA2b", "pdfX4"] {
        assert_eq!(read(&tagged(&d, json!({"standard": standard, "compatibility": "1.6"}))).len(), 1, "{standard}");
    }
    for settings in [json!({"compatibility": "1.3"}), json!({"standard": "pdfX3", "compatibility": "1.3"})] {
        let settings: PdfSettings = serde_json::from_value(settings).unwrap();
        let e = export(&d, &PdfOptions { settings, tagged: true, created: Some(0), ..Default::default() }).unwrap_err();
        assert!(matches!(&e, PdfError::BadSetting(why) if why.contains("PDF 1.4 or later")), "{e}");
    }
}

fn type_object(t: TextObject) -> Document {
    doc(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))])
}

/// The export of `d` without tags, content streams left readable.
fn untagged(d: &Document) -> Vec<u8> {
    let settings: PdfSettings = serde_json::from_value(json!({"compression": {"compressText": false}})).unwrap();
    export(d, &PdfOptions { settings, ..Default::default() }).unwrap()
}

/// Area type 120 points wide.
fn area(text: &str, hyphenate: bool) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, CharStyle { size: 20.0, ..style() });
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 140.0, 280.0)) };
    t.xf = Affine::IDENTITY;
    t.para.hyphenate = hyphenate;
    t
}

/// The space after a word ends a text object of a tagged file. See-through characters that overlap across it are
/// filled as outlines, so that the overlap is no darker than in a file without tags.
#[test]
fn see_through_words_that_overlap_across_a_space_are_filled_as_outlines() {
    for (stop, fill_opacity, outlined) in [(0.0, 0.5, true), (100.0, 0.5, false), (0.0, 1.0, false)] {
        let st = CharStyle { size: 48.0, tracking: -1000.0, fill_opacity, ..style() };
        let mut t = TextObject::point(Point::new(20.0, 80.0), "H\tH", st);
        t.para.tabs = vec![TabStop { position: stop, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let at = |byte: usize| layout.glyphs.iter().find(|g| g.byte == byte).unwrap().origin.x;
        assert!((at(2) - at(0) - stop).abs() < 1.0, "the second letter is at the tab stop: {} and {}", at(0), at(2));
        let d = type_object(t);
        // Text rendering mode 3 writes the characters without paint, beside the filled outlines.
        let unpainted = |pdf: &[u8]| String::from_utf8_lossy(pdf).contains("3 Tr");
        assert!(!unpainted(&untagged(&d)), "without tags, stop at {stop}, opacity {fill_opacity}");
        assert_eq!(unpainted(&tagged(&d, json!({}))), outlined, "with tags, stop at {stop}, opacity {fill_opacity}");
    }
}

/// The spaces of a tagged paragraph are in its content, also where a line or paragraph break, a tab or
/// a list marker is all that sets two words apart. A space that is typed there is the only one.
#[test]
fn the_words_of_a_tagged_paragraph_have_spaces_between_them() {
    let point = |text: &str| TextObject::point(Point::new(20.0, 60.0), text, style());
    let list = |text: &str| {
        let mut t = point(text);
        t.para.list = Some(ParaList::bulleted(Bullet::Dot));
        t
    };
    let mut vertical = point("One\nTwo");
    vertical.vertical = true;
    let mut unpainted = point("One\nTwo");
    unpainted.runs[0].style.fill = Paint::None;
    let red = CharStyle { fill: Paint::solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), ..style() };
    let mut two_runs = point("One\n");
    two_runs.runs.push(TextRun::new("Two", red.clone()));
    let mut inside_a_word = point("On");
    inside_a_word.runs.push(TextRun::new("e", red));
    for (case, t, expected) in [
        ("one word", point("One"), "One"),
        ("a typed space", point("One Two"), "One Two"),
        ("a paragraph break", point("One\nTwo"), "One Two"),
        ("a typed space before the break", point("One \nTwo"), "One Two"),
        ("a typed space after the break", point("One\n Two"), "One Two"),
        ("an empty paragraph between", point("One\n\nTwo"), "One Two"),
        ("an empty last paragraph", point("One\n"), "One "),
        ("a tab", point("One\tTwo"), "One Two"),
        ("several tabs", point("One\t\t\t\t\tTwo"), "One Two"),
        ("a list", list("One\nTwo"), "\u{2022} One \u{2022} Two"),
        ("a list item that starts with a space", list(" One"), "\u{2022} One"),
        ("vertical type", vertical, "One Two"),
        ("unpainted type", unpainted, "One Two"),
        ("a break between two styles", two_runs, "One Two"),
        ("two styles in a word", inside_a_word, "One"),
        ("lines that wrap", area("One two three four five six", false), "One two three four five six"),
        ("a hyphen of the word at the line's end", area("A well-known half-hearted effort", false), "A well-known half-hearted effort"),
    ] {
        let pdf = tagged(&type_object(t), json!({}));
        let [p] = &read(&pdf)[..] else { panic!("{case}: one paragraph") };
        assert_eq!((p.actual.as_deref(), in_content_order(&pdf).as_str()), (None, expected), "{case}");
    }
}

/// A forced line break keeps the words of a tagged paragraph apart, in the content or in `/ActualText`.
#[test]
fn a_forced_line_break_keeps_the_words_of_a_tagged_paragraph_apart() {
    let pdf = tagged(&type_object(TextObject::point(Point::new(20.0, 60.0), "One\u{2028}Two", style())), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    let text = p.actual.clone().unwrap_or_else(|| in_content_order(&pdf));
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["One", "Two"]);
}

/// Right-to-left type keeps its words apart as well.
#[test]
fn the_words_of_right_to_left_lines_stay_apart() {
    let Some(face) = super::hebrew_face() else {
        eprintln!("SKIPPED: the_words_of_right_to_left_lines_stay_apart; no font covers Hebrew");
        return;
    };
    let st = CharStyle { font_family: face.family.clone(), ..style() };
    let pdf = tagged(&type_object(TextObject::point(Point::new(120.0, 60.0), "שלום\nעולם", st)), json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    let text = p.actual.clone().unwrap_or_else(|| in_content_order(&pdf));
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["שלום", "עולם"]);
}

/// The hyphen that the layout adds to break a word is a soft hyphen in the text of a tagged paragraph.
#[test]
fn a_hyphen_that_breaks_a_word_is_a_soft_hyphen() {
    let text = "An unquestionably extraordinary internationalization";
    let t = area(text, true);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let hyphens = layout.glyphs.iter().filter(|g| g.len == 0).count();
    assert!(hyphens > 0, "the layout breaks a word");
    let d = type_object(t);
    let pdf = tagged(&d, json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    let read = in_content_order(&pdf);
    assert_eq!((p.actual.as_deref(), read.matches('\u{ad}').count()), (None, hyphens), "{read:?}");
    assert_eq!(read.replace('\u{ad}', ""), text);
    // Opened again, the file shows the hyphens like one without tags.
    assert_eq!(imported(&pdf), imported(&untagged(&d)));
}

/// Without tags the content has only the spaces that are typed, and a tagged file opens with the same type.
#[test]
fn a_file_without_tags_has_no_added_spaces() {
    let d = type_object(TextObject::point(Point::new(20.0, 60.0), "One\nTwo", style()));
    let plain = untagged(&d);
    assert_eq!(in_content_order(&plain), "OneTwo");
    assert_eq!(imported(&tagged(&d, json!({}))), imported(&plain));
}

/// A tab between words of two sizes opens as the same type objects with and without tags: one wider than
/// three ems of the smaller type, one narrower than the space of the larger type, and one that is wider than three
/// ems of the type beside it in a line that starts with a large letter.
#[test]
fn a_tab_between_two_sizes_keeps_the_line_whole() {
    let sized = |size: f64| CharStyle { size, ..style() };
    for (first, before, after, limits) in [(10.0, 10.0, 20.0, 30.0..60.0), (80.0, 80.0, 10.0, 0.0..10.0), (40.0, 10.0, 10.0, 30.0..120.0)] {
        let mut t = TextObject::point(Point::new(20.0, 90.0), "O", sized(first));
        t.runs.push(TextRun::new("ne\t\t", sized(before)));
        t.runs.push(TextRun::new("Two", sized(after)));
        let gap_of = |t: &TextObject| {
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            let at = |byte: usize| layout.glyphs.iter().find(|g| g.byte == byte).unwrap();
            let end = at(2).origin.x + at(2).advance;
            (end - at(0).origin.x, at(5).origin.x - end)
        };
        if before > after {
            // The first stop is 2 points past the word, and the second 2 points past that one.
            let end = gap_of(&t).0;
            t.para.tabs = [2.0, 4.0].map(|past| TabStop { position: end + past, align: TabAlign::Left, leader: String::new(), align_on: '.' }).into();
        }
        let gap = gap_of(&t).1;
        assert!(limits.contains(&gap), "{first}, {before} and {after} points: {gap}");
        let d = type_object(t);
        let words = |pdf: &[u8]| imported(pdf).iter().map(|t| t.split_whitespace().map(str::to_string).collect()).collect::<Vec<Vec<String>>>();
        let pdf = tagged(&d, json!({}));
        assert_eq!(in_content_order(&pdf), "One Two", "{first}, {before} and {after} points");
        assert_eq!(words(&pdf), words(&untagged(&d)), "{first}, {before} and {after} points");
    }
}

/// Words with a tab between them open as one type object, with and without tags: where the tab is narrower
/// than the space of the font, in wide type, in narrow type, in type that tracking closes up and in a type
/// object that is stretched or has almost no width, and where it is wider than three ems until tracking
/// closes the type up or the type object is condensed.
#[test]
fn a_tab_keeps_a_line_of_wide_or_narrow_type_whole() {
    for (h_scale, tracking, past, stretch) in [
        (150.0, 0.0, 5.0, 1.0),
        (200.0, 0.0, 1.0, 1.0),
        (50.0, 0.0, 2.0, 1.0),
        (100.0, -100.0, 1.0, 1.0),
        (100.0, 0.0, 5.0, 3.0),
        (100.0, 0.0, 1.0, 0.004),
        (100.0, -100.0, 21.0, 3.0),
        (100.0, 0.0, 80.0, 0.3),
    ] {
        let case = format!("{h_scale}%, tracking {tracking}, {past} points, stretched {stretch} times");
        let st = CharStyle { font_family: "JetBrains Mono".into(), size: 20.0, h_scale, tracking, ..style() };
        let mut t = TextObject::point(Point::new(20.0, 90.0), "One\tTwo", st);
        t.xf *= Affine::scale_non_uniform(stretch, 1.0);
        let places = |t: &TextObject| {
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            let at = |byte: usize| layout.glyphs.iter().find(|g| g.byte == byte).unwrap();
            let end = at(2).origin.x + at(2).advance;
            (end - at(0).origin.x, at(4).origin.x - end)
        };
        let end = places(&t).0;
        t.para.tabs = vec![TabStop { position: end + past, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        let gap = places(&t).1;
        assert!((gap - past).abs() < 1e-6, "{case}: {gap}");
        let d = type_object(t);
        let pdf = tagged(&d, json!({}));
        assert_eq!(in_content_order(&pdf), "One Two", "{case}");
        let opened = imported(&pdf);
        let [line] = &opened[..] else { panic!("{case}: {opened:?}") };
        assert_eq!(line.split_whitespace().collect::<Vec<_>>(), ["One", "Two"], "{case}");
        assert_eq!(imported(&untagged(&d)).len(), 1, "{case}");
    }
}

/// The space after a right-to-left letter that stands alone in left-to-right type is between the letter and
/// the next word, which is to its right.
#[test]
fn the_space_after_a_lone_right_to_left_letter_is_before_the_next_word() {
    let Some(face) = super::hebrew_face() else {
        eprintln!("SKIPPED: the_space_after_a_lone_right_to_left_letter_is_before_the_next_word; no font covers Hebrew");
        return;
    };
    let st = CharStyle { font_family: face.family.clone(), ..style() };
    let d = type_object(TextObject::point(Point::new(20.0, 60.0), "A א\tTwo", st));
    let words = |pdf: &[u8]| imported(pdf).iter().map(|t| t.split_whitespace().map(str::to_string).collect()).collect::<Vec<Vec<String>>>();
    let pdf = tagged(&d, json!({}));
    let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
    assert_eq!((p.actual.as_deref(), in_content_order(&pdf).as_str()), (None, "A א Two"));
    assert_eq!(words(&pdf), words(&untagged(&d)));
}

/// The element spells its text out where the font has no space to write between two lines.
#[test]
fn a_font_without_a_space_leaves_the_words_to_actual_text() {
    let font = vectorcraft_text::test_fonts::limited_font("Pdfnospace Sans", "PdfnospaceSans-Regular", "OneTw").unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    let st = CharStyle { font_family: "Pdfnospace Sans".into(), ..style() };
    for (text, actual) in [("One\nTwo", Some("One\nTwo")), ("One", None)] {
        let pdf = tagged(&type_object(TextObject::point(Point::new(20.0, 60.0), text, st.clone())), json!({}));
        let [p] = &read(&pdf)[..] else { panic!("one paragraph") };
        assert_eq!(p.actual.as_deref(), actual, "{text:?}");
    }
}

/// Fast Web View rearranges the objects and a password encrypts the strings after the file is
/// tagged: it still opens, with its text and its tree.
#[test]
fn a_tagged_file_can_be_linearized_and_encrypted() {
    let d = doc(vec![rect(10.0), type_at(60.0, "Kept")]);
    for password in [None, Some("secret")] {
        let mut v = json!({"fastWebView": true, "advanced": {"outlineText": false}});
        if let Some(p) = password {
            v["security"] = json!({"openPassword": p});
        }
        let settings: PdfSettings = serde_json::from_value(v).unwrap();
        let pdf = export(&d, &PdfOptions { settings, tagged: true, ..Default::default() }).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("/Linearized"));
        let opts = ImportOptions { password: password.map(str::to_string), text_as: TextAs::Text, ..Default::default() };
        let back = import_with_report(&pdf, &opts).unwrap().document;
        let mut text = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                text.push(t.plain_text());
            }
        });
        assert_eq!(text, ["Kept"], "password {password:?}");
        let file = crate::pages::open(&pdf, password).unwrap();
        let xref = file.xref();
        let catalog = xref.get::<craft::pdf::syntax::object::Dict<'_>>(xref.root_id()).unwrap();
        let root = catalog.get::<craft::pdf::syntax::object::Dict<'_>>(b"StructTreeRoot").expect("a structure tree");
        assert!(root.get::<craft::pdf::syntax::object::Dict<'_>>(b"K").is_some());
    }
}
