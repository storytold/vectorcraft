//! The layouts `XMPMeta.serialize` and `serializeToArray` write a packet in.

use super::{PACKET, realm, string, thrown, truth};
use crate::xmp::alias::{Alias, AliasForm, Aliases};
use crate::xmp::write::{DEFAULT_PADDING, Layout, Padding, THUMBNAIL_BYTES, nodes, write};
use crate::xmp::{self, Form, Item, Meta, PACKET_BYTES_WRITTEN, Prop, Registry, Value, XmpError};
use crate::{JsValue, LimitKind, Limits, RunErrorKind};

/// `m` is empty metadata, `NS` a registered namespace with the prefix `ex`, and `OMIT`, `READ` …
/// the serialize options.
const SETUP: &str = "var DC = XMPConst.NS_DC, NS = 'http://example.com/ns/'; XMPMeta.registerNamespace(NS, 'ex'); var m = new XMPMeta();
    var OMIT = XMPConst.SERIALIZE_OMIT_PACKET_WRAPPER, READ = XMPConst.SERIALIZE_READ_ONLY_PACKET, COMPACT = XMPConst.SERIALIZE_USE_COMPACT_FORMAT,
        PLAIN = XMPConst.SERIALIZE_USE_PLAIN_XMP, THUMB = XMPConst.SERIALIZE_INCLUDE_THUMBNAIL_PAD, EXACT = XMPConst.SERIALIZE_EXACT_PACKET_LENGTH,
        ALIAS = XMPConst.SERIALIZE_WRITE_ALIAS_COMMENTS;
";

/// The start of the element around a packet's `rdf:RDF`.
const META: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">"; // brand-ok: the XMP namespace the files use

fn text(src: &str) -> String {
    string(&format!("{SETUP}{src}"))
}

fn error(src: &str) -> String {
    thrown(&format!("{SETUP}{src}"))
}

fn holds(src: &str) {
    truth(&format!("{SETUP}{src}"));
}

fn is_text(p: &Prop) -> bool {
    matches!(p.value, Value::Simple { uri: false, .. })
}

/// Every kind of value reads back the same from each layout. A compact packet gives the simple
/// texts first.
#[test]
fn every_layout_reads_back_the_same_metadata() {
    let packet = PACKET
        .replace("<dc:format>", "<dc:source rdf:resource='http://s/?a=1&amp;b=2'/><dc:type> a&#10;&#9;\"b\" &lt;c&gt; \u{e9} </dc:type><dc:format>")
        .replace(
            "<dc:subject>",
            "<dc:relation><rdf:Bag>\n <rdf:li rdf:parseType='Resource'> <dc:x a:k='&quot;/&gt;' xmlns:a='http://a/'> 1 </dc:x>\n </rdf:li></rdf:Bag></dc:relation>\
             <dc:rights>a <dc:x> <dc:y/> </dc:x> b</dc:rights><dc:subject>",
        );
    let mut registry = Registry::default();
    let meta = xmp::parse(&packet, &mut registry).unwrap();
    assert_eq!(meta.props.len(), 9);
    let mut texts_first = meta.clone();
    texts_first.props.sort_by_key(|p| !is_text(p));
    assert_ne!(texts_first, meta, "the metadata has a text after another value");
    let mut aliases = Aliases::default();
    let alias = Alias { ns: xmp::DC.into(), name: "format".into(), form: AliasForm::Simple };
    let growth = aliases.growth("http://example.com/ns/", "kind", &alias).unwrap();
    aliases.add("http://example.com/ns/".into(), "kind".into(), alias, growth);
    for bits in 0..16 {
        for (indent, newline, base_indent) in [("  ", "\n", 0), ("", "", 0), ("\t", "\r\n", 3), (" ", "", 2), ("", "\r", 5)] {
            let layout = Layout {
                wrapper: bits & 1 == 0,
                read_only: bits & 2 != 0,
                compact: bits & 4 != 0,
                alias_comments: bits & 8 != 0,
                padding: Padding::Add(150),
                indent: indent.into(),
                newline: newline.into(),
                base_indent,
                ..Layout::default()
            };
            let out = write(&meta, &registry, &aliases, &layout).unwrap();
            let want = if layout.compact { &texts_first } else { &meta };
            assert_eq!(xmp::parse(&out, &mut registry).as_ref(), Ok(want), "{layout:?}\n{out}");
            assert_eq!(out.contains("<!--"), layout.alias_comments, "{out}");
            let found = xmp::find_packet(out.as_bytes()).map(|span| (span.start, span.end, span.writeable));
            assert_eq!(found, layout.wrapper.then_some((0, out.len(), !layout.read_only)), "{layout:?}");
            let element = &out[out.find("<x:xmpmeta").unwrap()..out.find("</x:xmpmeta>").unwrap() + "</x:xmpmeta>".len()];
            let read = craft_xml::Options { drop_blank_text: false, ..Default::default() }.strict().parse(element.as_bytes()).unwrap();
            assert_eq!(nodes(element), read.node_count(), "{element}");
            assert_eq!(xmp::pad_size(&out), if layout.wrapper { 150 + newline.len() } else { 0 }, "{layout:?}");
        }
    }
}

#[test]
fn indents_and_newlines_are_those_asked_for() {
    let start = "m.setProperty(DC, 'format', 'f'); m.appendArrayItem(DC, 'subject', 0, 'one', XMPConst.PROP_IS_ARRAY); ";
    let lines = [
        META,
        ">><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
        ">>>><rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">",
        ">>>>>><dc:format>f</dc:format>",
        ">>>>>><dc:subject>",
        ">>>>>>>><rdf:Bag>",
        ">>>>>>>>>><rdf:li>one</rdf:li>",
        ">>>>>>>></rdf:Bag>",
        ">>>>>></dc:subject>",
        ">>>></rdf:Description>",
        ">></rdf:RDF>",
        "</x:xmpmeta>",
    ];
    let laid_out = |indent: &str, newline: &str, base: &str| {
        lines
            .map(|line| format!("{base}{}{}", indent.repeat((line.len() - line.trim_start_matches('>').len()) / 2), line.trim_start_matches('>')))
            .join(newline)
    };
    let default = laid_out("  ", "\n", "");
    for args in ["OMIT", "OMIT, 0", "OMIT, undefined, undefined, undefined, undefined", "OMIT, null, null, null, null", "OMIT, 0, '  ', '\\n', 0"] {
        assert_eq!(text(&format!("{start}m.serialize({args})")), default, "{args}");
    }
    assert_eq!(text(&format!("{start}m.serialize(OMIT, 0, '\\t', '\\r\\n', 2)")), laid_out("\t", "\r\n", "\t\t"));
    assert_eq!(text(&format!("{start}m.serialize(OMIT, 0, '', '')")), laid_out("", "", ""));
    // The wrapper is no element, so the base indent leaves it at the start of its lines.
    let wrapped = text(&format!("{start}m.serialize(READ, 0, ' ', '\\n', 3)"));
    let inside = wrapped
        .strip_prefix("<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n")
        .and_then(|s| s.strip_suffix("\n<?xpacket end=\"r\"?>"));
    assert_eq!(inside, Some(laid_out(" ", "\n", "   ").as_str()));
    holds(&format!(
        "{start}String.fromCharCode.apply(null, m.serializeToArray(OMIT, 0, '\\t', '\\r\\n', 2)) === m.serialize(OMIT, 0, '\\t', '\\r\\n', 2)"
    ));
}

#[test]
fn a_compact_packet_writes_texts_as_attributes() {
    let out = text("m.setProperty(DC, 'format', 'a\\n\"b\" & c'); m.setProperty(NS, 'p', ''); m.serialize(OMIT | COMPACT, 0, '', '')");
    let want = format!(
        "{META}<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:ex=\"http://example.com/ns/\" \
         dc:format=\"a&#10;&quot;b&quot; &amp; c\" ex:p=\"\"/></rdf:RDF></x:xmpmeta>"
    );
    assert_eq!(out, want);
    assert!(text("m.serialize(OMIT | COMPACT)").contains("<rdf:Description rdf:about=\"\"/>"), "empty metadata");
}

/// An element has at most 1,024 attributes, so a compact packet writes the texts past them as
/// elements.
#[test]
fn a_compact_packet_keeps_to_the_attributes_an_element_may_have() {
    let mut registry = Registry::default();
    registry.register("http://n/", "n").unwrap();
    let value = |n: usize| Value::Simple { text: format!("v{n}"), uri: false };
    let props: Vec<Prop> = (0..1100).map(|n| Prop { ns: "http://n/".into(), name: format!("p{n}"), value: value(n) }).collect();
    let meta = Meta { props, ..Meta::default() };
    let out = write(&meta, &registry, &Aliases::default(), &Layout { compact: true, ..Layout::default() }).unwrap();
    // Beside `rdf:about` and one declaration there is room for 1,022.
    assert!(out.contains(" n:p1021=\"v1021\">") && out.contains("<n:p1022>v1022</n:p1022>"), "{out}");
    assert_eq!(out.matches("<n:p").count(), 1100 - 1022);
    assert_eq!(xmp::parse(&out, &mut registry), Ok(meta));
}

#[test]
fn padding_is_added_before_the_trailer() {
    for (newline, line) in [("'\\n'", format!("{}\n", " ".repeat(99))), ("'\\r\\n'", format!("{}\r\n", " ".repeat(98))), ("''", " ".repeat(100))] {
        let packets = text(&format!(
            "m.setProperty(DC, 'format', 'f'); [m.serialize(READ, 0, '', {newline}), m.serialize(READ, 250, '', {newline})].join('|')"
        ));
        let (plain, padded) = packets.split_once('|').unwrap();
        let (body, trailer) = plain.split_at(plain.rfind("<?xpacket").unwrap());
        assert_eq!(padded, format!("{body}{line}{line}{}{trailer}", " ".repeat(50)), "{newline}");
    }
    holds("m.serializeToArray(0, 7).length === m.serializeToArray(READ).length + 7");
    assert!(text("m.serialize(READ, 3)").ends_with("</x:xmpmeta>\n   <?xpacket end=\"r\"?>"));
}

/// A padding of 0 is the default amount in a writable packet, and none in a read-only one.
#[test]
fn a_writable_packet_has_padding_by_default() {
    let padding = format!("{}\n", " ".repeat(99)).repeat(DEFAULT_PADDING / 100);
    for args in ["", "0", "0, 0", "0, null", "0, undefined, '  '", "0, 2000"] {
        let out = text(&format!("m.serialize({args})"));
        assert!(out.ends_with(&format!("</x:xmpmeta>\n{padding}<?xpacket end=\"w\"?>")), "{args}: {out}");
    }
    for args in ["READ", "READ, 0"] {
        assert!(text(&format!("m.serialize({args})")).ends_with("</x:xmpmeta>\n<?xpacket end=\"r\"?>"), "{args}");
    }
    holds("m.serializeToArray().length === m.serializeToArray(READ).length + 2000");
}

/// The default padding never makes a packet longer than one may be; other padding is refused then.
#[test]
fn the_default_padding_leaves_a_long_packet_within_the_limit() {
    let mut registry = Registry::default();
    registry.register("http://n/", "n").unwrap();
    let of_length = |n: usize| {
        let value = Value::Simple { text: "x".repeat(n), uri: false };
        Meta { props: vec![Prop { ns: "http://n/".into(), name: "p".into(), value }], ..Meta::default() }
    };
    let written = |meta: &Meta, layout: Layout| write(meta, &registry, &Aliases::default(), &layout).map(|out| out.len());
    let around = written(&of_length(0), Layout { padding: Padding::Add(0), ..Layout::default() }).unwrap();
    for (room, want) in [(0, 0), (500, 500), (DEFAULT_PADDING + 1, DEFAULT_PADDING)] {
        let meta = of_length(xmp::MAX_BYTES - around - room);
        assert_eq!(written(&meta, Layout::default()), Ok(xmp::MAX_BYTES - room + want), "{room} bytes left");
        let over = Layout { padding: Padding::Add(room + 1), ..Layout::default() };
        assert_eq!(written(&meta, over), Err(XmpError::TooLarge), "{room} bytes left");
    }
    // The space for a thumbnail comes first, and the default padding takes what is left.
    let thumbnail = || Layout { thumbnail_pad: true, ..Layout::default() };
    let meta = of_length(xmp::MAX_BYTES - around - THUMBNAIL_BYTES - 500);
    assert_eq!(written(&meta, thumbnail()), Ok(xmp::MAX_BYTES));
    let meta = of_length(xmp::MAX_BYTES - around - THUMBNAIL_BYTES + 1);
    assert_eq!(written(&meta, thumbnail()), Err(XmpError::TooLarge));
}

/// The line ends between elements count toward the nodes a read takes, so a packet they make too
/// large is not written.
#[test]
fn a_packet_with_more_nodes_than_a_read_takes_is_refused() {
    let mut registry = Registry::default();
    registry.register("http://n/", "n").unwrap();
    let items = vec![Item { text: "x".into(), lang: None }; 400_000];
    let value = Value::Array { form: Form::Bag, items };
    let meta = Meta { props: vec![Prop { ns: "http://n/".into(), name: "p".into(), value }], ..Meta::default() };
    let layout = |newline: &str| Layout { padding: Padding::Add(0), indent: String::new(), newline: newline.into(), ..Layout::default() };
    // Each item is an element and its text, and a line end after it makes three nodes.
    let out = write(&meta, &registry, &Aliases::default(), &layout("")).unwrap();
    assert_eq!(xmp::parse(&out, &mut registry), Ok(meta.clone()));
    assert_eq!(write(&meta, &registry, &Aliases::default(), &layout("\n")).map(|out| out.len()), Err(XmpError::TooLarge));
}

/// The exact length counts the packet's bytes in UTF-8.
#[test]
fn an_exact_length_is_met_with_padding_or_refused() {
    let start = "m.setProperty(DC, 'format', 'caf\\u00E9'); var least = m.serializeToArray(READ).length; ";
    holds(&format!(
        "{start} var lengths = [least, least + 1, least + 1234].map(function (n) {{ return m.serializeToArray(EXACT, n).length - n; }}); lengths.join() === '0,0,0'"
    ));
    assert_eq!(text(&format!("{start} m.serialize(EXACT | COMPACT | READ, 4000)")).len(), 4000);
    let refused = text(&format!(
        "{start} var said = 'no error'; try {{ m.serialize(EXACT, least - 1); }} catch (e) {{ said = e.name + ': ' + e.message; }} said.replace(String(least), 'N')"
    ));
    assert_eq!(refused, "RangeError: XMPMeta.serialize: the packet takes N bytes without padding");
    assert!(error("m.serialize(EXACT)").starts_with("RangeError: XMPMeta.serialize: the packet takes "), "a length left out is 0");
}

#[test]
fn space_for_a_thumbnail_is_added_without_one() {
    let added = |start: &str, args: &str| text(&format!("{start}; String(m.serialize({args}).length - m.serialize(READ).length)"));
    assert_eq!(added("", "THUMB"), (DEFAULT_PADDING + THUMBNAIL_BYTES).to_string());
    assert_eq!(added("", "THUMB | READ"), THUMBNAIL_BYTES.to_string());
    assert_eq!(added("", "THUMB, 5"), (THUMBNAIL_BYTES + 5).to_string());
    for name in ["Thumbnail", "Thumbnails"] {
        let start = format!("m.appendArrayItem(XMPConst.NS_XMP, '{name}', 0, 'x', XMPConst.PROP_IS_ARRAY)");
        assert_eq!(added(&start, "THUMB, 5"), "5", "{name}");
    }
}

#[test]
fn aliases_with_a_value_are_named_in_comments() {
    let start = "m.setProperty(DC, 'format', 'f'); m.appendArrayItem(DC, 'creator', 0, 'Ann', XMPConst.PROP_IS_ARRAY | XMPConst.ARRAY_IS_ORDERED);
        m.setLocalizedText(DC, 'title', null, 'x-default', 'T'); m.setProperty(NS, 'own', 'o');
        XMPMeta.registerAlias(NS, 'a--b-', DC, 'format', 0); XMPMeta.registerAlias(NS, 'by', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY);
        XMPMeta.registerAlias(NS, 'heading', DC, 'title', XMPConst.ALIAS_TO_ALT_TEXT); XMPMeta.registerAlias(NS, 'none', DC, 'source', 0);
        XMPMeta.registerAlias(NS, 'own', DC, 'format', 0); ";
    let want = [
        "<!-- ex:a- -b- is an alias of dc:format -->",
        "<!-- ex:by is an alias of dc:creator[1] -->",
        "<!-- ex:heading is an alias of dc:title[@xml:lang=\"x-default\"] -->",
    ];
    for options in ["ALIAS", "ALIAS | COMPACT", "ALIAS | OMIT"] {
        let out = text(&format!("{start} m.serialize({options}, 0, '')"));
        let comments: Vec<&str> = out.lines().filter(|line| line.starts_with("<!--")).collect();
        assert_eq!(comments, want, "{options}");
        holds(&format!(
            "{start} var n = new XMPMeta(m.serialize({options})); n.getProperty(NS, 'by').value === 'Ann' && n.getProperty(DC, 'format').value === 'f'"
        ));
    }
    assert!(!text(&format!("{start} m.serialize()")).contains("<!--"));
}

/// The elements inside a structure, a value with a qualifier and an array of structures are on lines of
/// their own, in the layout asked for and not in the one a packet was read in.
#[test]
fn the_inside_of_a_structure_takes_the_layout() {
    let start = "m.setStructField(NS, 's', NS, 'a', '1'); m.setStructField(NS, 's/ex:b', NS, 'c', ' 2 '); m.setProperty(NS, 'q', 'v');
        m.setQualifier(NS, 'q', NS, 'w', 'x'); m.appendArrayItem(NS, 'l', XMPConst.PROP_IS_STRUCT, null, XMPConst.PROP_IS_ARRAY);
        m.setStructField(NS, 'l[1]', NS, 'k', 'y');";
    let declared = "xmlns:ex=\"http://example.com/ns/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"";
    let (structure, qualified, array) = (
        format!("<ex:s {declared} rdf:parseType=\"Resource\">"),
        format!("<ex:q {declared} rdf:parseType=\"Resource\">"),
        format!("<ex:l {declared}>"),
    );
    let lines = [
        (0, META),
        (1, "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">"),
        (2, "<rdf:Description rdf:about=\"\">"),
        (3, structure.as_str()),
        (4, "<ex:a>1</ex:a>"),
        (4, "<ex:b rdf:parseType=\"Resource\">"),
        (5, "<ex:c> 2 </ex:c>"),
        (4, "</ex:b>"),
        (3, "</ex:s>"),
        (3, qualified.as_str()),
        (4, "<rdf:value>v</rdf:value>"),
        (4, "<ex:w>x</ex:w>"),
        (3, "</ex:q>"),
        (3, array.as_str()),
        (4, "<rdf:Bag>"),
        (5, "<rdf:li rdf:parseType=\"Resource\">"),
        (6, "<ex:k>y</ex:k>"),
        (5, "</rdf:li>"),
        (4, "</rdf:Bag>"),
        (3, "</ex:l>"),
        (2, "</rdf:Description>"),
        (1, "</rdf:RDF>"),
        (0, "</x:xmpmeta>"),
    ];
    let layouts = [
        ("OMIT", "  ", "\n", 0),
        ("OMIT, 0, '\\t', '\\r\\n', 2", "\t", "\r\n", 2),
        ("OMIT, 0, ' ', ''", " ", "", 0),
        ("OMIT, 0, '', '\\n'", "", "\n", 0),
        ("OMIT, 0, '', ''", "", "", 0),
    ];
    for (args, indent, newline, base) in layouts {
        let want = lines.map(|(level, line)| format!("{}{line}", indent.repeat(base + level))).join(newline);
        assert_eq!(text(&format!("{start} m.serialize({args})")), want, "{args}");
        for (before, ..) in layouts {
            assert_eq!(text(&format!("{start} new XMPMeta(m.serialize({before})).serialize({args})")), want, "{before}, then {args}");
        }
    }
}

/// Spaces that are a value, or that are beside other text, in an XML literal or under `xml:space`, are
/// no indentation, and none is added there.
#[test]
fn spaces_that_belong_to_a_kept_value_stay() {
    for (value, want) in [
        // Between elements a carriage return written as a reference is a space like the others.
        ("<ex:p rdf:parseType='Resource'> &#13;\t<ex:a> \n </ex:a> </ex:p>", ">\n\t\t\t\t<ex:a> \n </ex:a>\n\t\t\t</ex:p>\n"),
        ("<ex:p rdf:parseType='Resource'><ex:a/><ex:b></ex:b></ex:p>", ">\n\t\t\t\t<ex:a/>\n\t\t\t\t<ex:b/>\n\t\t\t</ex:p>\n"),
        ("<ex:p>x <ex:b> <ex:c/> </ex:b> </ex:p>", ">x <ex:b> <ex:c/> </ex:b> </ex:p>\n"),
        ("<ex:p> <ex:b><ex:c/></ex:b>\u{a0}</ex:p>", "> <ex:b><ex:c/></ex:b>\u{a0}</ex:p>\n"),
        ("<ex:p rdf:parseType='Literal'> <ex:b> <ex:c/></ex:b> </ex:p>", "> <ex:b> <ex:c/></ex:b> </ex:p>\n"),
        ("<ex:p rdf:parseType='Literal'><ex:b><ex:c/></ex:b><ex:c/></ex:p>", "><ex:b><ex:c/></ex:b><ex:c/></ex:p>\n"),
        (
            "<ex:p rdf:parseType='Resource'> <ex:a xml:space='preserve'> <ex:b> <ex:c/> </ex:b></ex:a> <ex:d xml:space='default'> <ex:c/></ex:d></ex:p>",
            ">\n\t\t\t\t<ex:a xml:space=\"preserve\"> <ex:b> <ex:c/> </ex:b></ex:a>\n\t\t\t\t<ex:d xml:space=\"default\">\n\t\t\t\t\t<ex:c/>\n\t\t\t\t</ex:d>\n\t\t\t</ex:p>\n",
        ),
        // A `parseType` counts without a prefix, and with one only in the RDF namespace, whatever the
        // prefix is.
        ("<ex:p parseType='Literal'> <ex:a>1</ex:a> </ex:p>", "> <ex:a>1</ex:a> </ex:p>\n"),
        ("<ex:p rdf:parseType='Resource' xmlns:parseType='urn:p'> <ex:a>1</ex:a> </ex:p>", ">\n\t\t\t\t<ex:a>1</ex:a>\n\t\t\t</ex:p>\n"),
        (
            "<ex:p rdf:parseType='Resource' xmlns:o='urn:o' o:parseType='Literal'> <ex:a>1</ex:a> </ex:p>",
            ">\n\t\t\t\t<ex:a>1</ex:a>\n\t\t\t</ex:p>\n",
        ),
        ("<ex:p xmlns:r='http://www.w3.org/1999/02/22-rdf-syntax-ns#' r:parseType='Literal'> <ex:a>1</ex:a> </ex:p>", "> <ex:a>1</ex:a> </ex:p>\n"),
        (
            "<ex:p rdf:parseType='Resource'> <ex:a xmlns:rdf='urn:o' rdf:parseType='Literal'> <ex:b/> </ex:a> <ex:c rdf:parseType='Literal'> <ex:b/> </ex:c> </ex:p>",
            ">\n\t\t\t\t<ex:a xmlns:rdf=\"urn:o\" rdf:parseType=\"Literal\">\n\t\t\t\t\t<ex:b/>\n\t\t\t\t</ex:a>\n\t\t\t\t<ex:c rdf:parseType=\"Literal\"> <ex:b/> </ex:c>\n\t\t\t</ex:p>\n",
        ),
    ] {
        let packet = format!(
            "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>{value}</rdf:Description></rdf:RDF>"
        );
        let mut registry = Registry::default();
        let meta = xmp::parse(&packet, &mut registry).unwrap();
        let layout = Layout { wrapper: false, indent: "\t".into(), ..Layout::default() };
        let out = write(&meta, &registry, &Aliases::default(), &layout).unwrap();
        assert!(out.contains(want), "{value}\n{out}");
        assert_eq!(xmp::parse(&out, &mut registry), Ok(meta), "{out}");
    }
}

/// An `xml:space` on the description, or on an element around it, is not kept, and the structures inside
/// are read as they are without it.
#[test]
fn an_xml_space_around_a_property_changes_nothing() {
    let read = |rdf: &str, description: &str| {
        let packet = format!(
            "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'{rdf}><rdf:Description xmlns:ex='http://example.com/ns/'{description}>\
             <ex:p rdf:parseType='Resource'> <ex:a> 1 </ex:a> </ex:p></rdf:Description></rdf:RDF>"
        );
        xmp::parse(&packet, &mut Registry::default()).unwrap()
    };
    let plain = read("", "");
    let Value::Other { xml, .. } = &plain.props[0].value else { panic!("the structure is kept as XML") };
    assert!(xml.ends_with("\"Resource\"><ex:a> 1 </ex:a></ex:p>"), "{xml}");
    assert_eq!(read("", " xml:space='preserve'"), plain);
    assert_eq!(read(" xml:space='preserve'", ""), plain);
}

/// The metadata of a packet whose one property `n:p` is a structure with the content `fields`.
fn structure(fields: &str, registry: &mut Registry) -> Meta {
    let packet = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:n='http://n/'>\
         <n:p rdf:parseType='Resource'>{fields}</n:p></rdf:Description></rdf:RDF>"
    );
    xmp::parse(&packet, registry).unwrap()
}

/// The lines inside a structure count toward the nodes a read takes.
#[test]
fn a_structure_with_more_lines_than_a_read_takes_is_refused() {
    let mut registry = Registry::default();
    let meta = structure(&"<n:a>x</n:a>".repeat(400_000), &mut registry);
    let layout = |newline: &str| Layout { padding: Padding::Add(0), indent: String::new(), newline: newline.into(), ..Layout::default() };
    // Each field is an element and its text, and a line end after it makes three nodes.
    let out = write(&meta, &registry, &Aliases::default(), &layout("")).unwrap();
    assert_eq!(xmp::parse(&out, &mut registry).as_ref(), Ok(&meta));
    assert_eq!(write(&meta, &registry, &Aliases::default(), &layout("\n")).map(|out| out.len()), Err(XmpError::TooLarge));
}

/// A structure is charged for each line inside it at its own level: beside the eight lines counted for
/// the elements around the properties, the count is exact.
#[test]
fn a_layout_counts_the_lines_inside_a_structure() {
    let deep = format!("{}{}", "<n:a>".repeat(60), "</n:a>".repeat(60));
    for (name, fields) in [("wide", "<n:a><n:b/><n:c>1</n:c></n:a><n:b></n:b>".repeat(500)), ("deep", deep)] {
        let mut registry = Registry::default();
        let meta = structure(&fields, &mut registry);
        let written = |layout: &Layout| write(&meta, &registry, &Aliases::default(), layout).unwrap().len();
        let bare = Layout { padding: Padding::Add(0), indent: String::new(), newline: String::new(), ..Layout::default() };
        let least = written(&bare);
        for (indent, newline, base_indent) in [(" ", "", 0), ("", "\r\n", 0), ("\t\t", "\n", 7)] {
            let layout = Layout { indent: indent.into(), newline: newline.into(), base_indent, ..bare.clone() };
            let (added, counted) = (written(&layout) - least, layout.bytes(&meta, &Aliases::default()));
            let around = 8 * (newline.len() + indent.len() * (base_indent + 5));
            assert!(added > 0 && added <= counted && counted <= added + around, "{name}: {added} bytes added, {counted} counted: {layout:?}");
        }
    }
}

#[test]
fn layout_arguments_that_cannot_be_met_are_refused() {
    let whole = |name: &str, most: usize| format!("RangeError: XMPMeta.serialize: {name} is a whole number from 0 to {most}");
    let spacing = |name: &str| format!("RangeError: XMPMeta.serialize: {name} holds at most 64 spaces, tabs, carriage returns and line feeds");
    let combined = |a: &str, b: &str| format!("Error: XMPMeta.serialize: SERIALIZE_{a} and SERIALIZE_{b} cannot be combined");
    let cases = [
        ("OMIT | READ", combined("OMIT_PACKET_WRAPPER", "READ_ONLY_PACKET")),
        ("OMIT | THUMB", combined("OMIT_PACKET_WRAPPER", "INCLUDE_THUMBNAIL_PAD")),
        ("OMIT | EXACT, 9000", combined("OMIT_PACKET_WRAPPER", "EXACT_PACKET_LENGTH")),
        ("THUMB | EXACT, 90000", combined("INCLUDE_THUMBNAIL_PAD", "EXACT_PACKET_LENGTH")),
        ("OMIT, 1", "Error: XMPMeta.serialize: padding needs a packet wrapper".into()),
        ("PLAIN", "RangeError: XMPMeta.serialize: the value 0x80 is not available yet".into()),
        ("0x800", "RangeError: XMPMeta.serialize: the value 0x800 is not available yet".into()),
        ("-1", "RangeError: XMPMeta.serialize: the value -1 is not available yet".into()),
        ("NaN", "RangeError: XMPMeta.serialize: the value NaN is not available yet".into()),
        ("''", "TypeError: XMPMeta.serialize: options is not a number".into()),
        ("false", "TypeError: XMPMeta.serialize: options is not a number".into()),
        ("'32'", "TypeError: XMPMeta.serialize: options is not a number".into()),
        ("[]", "TypeError: XMPMeta.serialize: options is not a number".into()),
        ("0, -1", whole("padding", xmp::MAX_BYTES)),
        ("0, 1.5", whole("padding", xmp::MAX_BYTES)),
        ("0, NaN", whole("padding", xmp::MAX_BYTES)),
        ("0, 8388609", whole("padding", xmp::MAX_BYTES)),
        ("0, 1e300", whole("padding", xmp::MAX_BYTES)),
        ("0, '5'", "TypeError: XMPMeta.serialize: padding is not a number".into()),
        ("0, 8388608", "RangeError: XMPMeta.serialize: the XMP data is too large".into()),
        ("0, 0, 2", "TypeError: XMPMeta.serialize: indent is not a string".into()),
        ("0, 0, '--'", spacing("indent")),
        ("0, 0, '\\u00A0'", spacing("indent")),
        ("0, 0, new Array(66).join(' ')", spacing("indent")),
        ("0, 0, ' ', 10", "TypeError: XMPMeta.serialize: newline is not a string".into()),
        ("0, 0, ' ', '<br/>'", spacing("newline")),
        ("0, 0, ' ', '\\n', '1'", "TypeError: XMPMeta.serialize: baseIndent is not a number".into()),
        ("0, 0, ' ', '\\n', -1", whole("baseIndent", 1000)),
        ("0, 0, ' ', '\\n', 1001", whole("baseIndent", 1000)),
    ];
    for (args, want) in cases {
        assert_eq!(error(&format!("m.serialize({args})")), want, "{args}");
    }
    assert_eq!(error("m.serializeToArray('32')"), "TypeError: XMPMeta.serializeToArray: options is not a number");
    assert_eq!(error("m.serializeToArray(0, '5')"), "TypeError: XMPMeta.serializeToArray: padding is not a number");
    holds("m.serialize(0, 0, new Array(65).join(' '), '\\n', 1000).length > 64000");
}

/// Padding, a set length, deep indents and alias comments take fuel and room before the first byte
/// of the packet is written.
#[test]
fn a_layout_takes_fuel_and_room_before_it_is_written() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var wide = new Array(65).join(' ');
         for (var n = 0; n < 60; n++) m.appendArrayItem(DC, 'subject', 0, 'x', XMPConst.PROP_IS_ARRAY);
         var fields = new XMPMeta(); for (var n = 0; n < 60; n++) fields.setStructField(NS, 's', NS, 'f' + n, 'x'); 0"
    );
    realm.run(&src).unwrap();
    let calls = [
        "m.serialize(0, 4000000)",
        "m.serialize(EXACT, 4000000)",
        "m.serialize(0, 0, wide, '\\n', 1000)",
        "fields.serialize(0, 0, wide, '\\n', 1000)",
    ];
    for call in calls {
        for kind in [LimitKind::Fuel, LimitKind::Heap] {
            realm.set_limits(Limits::default());
            realm.interp().collect_for_room();
            let baseline = realm.interp().settled_heap_bytes();
            realm.set_limits(match kind {
                LimitKind::Fuel => Limits { fuel: 5_000, ..Limits::default() },
                _ => Limits { heap_bytes: baseline + (2 << 20), ..Limits::default() },
            });
            PACKET_BYTES_WRITTEN.with(|bytes| bytes.set(0));
            let result = realm.run(&format!("{call}; 0"));
            assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(kind)), "{call}: {result:?}");
            assert_eq!(PACKET_BYTES_WRITTEN.with(std::cell::Cell::get), 0, "{call}, {kind:?}");
        }
        realm.set_limits(Limits::default());
        let length = realm.run(&format!("{call}.length")).unwrap();
        assert!(matches!(length, JsValue::Number(n) if n > 3_900_000.0), "{call}: {length:?}");
        let written = PACKET_BYTES_WRITTEN.with(std::cell::Cell::get);
        assert!(written > 3_900_000, "{call} wrote {written} bytes");
    }
}

/// The bytes a layout is charged for are at least those it adds, also for alias comments with names
/// full of hyphens.
#[test]
fn a_layout_counts_at_least_what_it_adds() {
    let mut registry = Registry::default();
    let prefix = format!("a{}", "-".repeat(xmp::MAX_PREFIX_BYTES - 1));
    registry.register("u:", &prefix).unwrap();
    let mut aliases = Aliases::default();
    let mut props = Vec::new();
    for n in 0..50 {
        let name = format!("p{n}");
        props.push(Prop { ns: "u:".into(), name: name.clone(), value: Value::Simple { text: String::new(), uri: false } });
        let (alias, from) = (Alias { ns: "u:".into(), name, form: AliasForm::Simple }, format!("q{n}"));
        let growth = aliases.growth("u:", &from, &alias).unwrap();
        aliases.add("u:".into(), from, alias, growth);
    }
    let meta = Meta { props, ..Meta::default() };
    let bare = Layout { padding: Padding::Add(0), indent: String::new(), newline: String::new(), ..Layout::default() };
    let least = write(&meta, &registry, &aliases, &bare).unwrap().len();
    for layout in [
        Layout { alias_comments: true, ..bare.clone() },
        Layout { padding: Padding::Default, ..bare.clone() },
        Layout { alias_comments: true, thumbnail_pad: true, padding: Padding::Add(77), base_indent: 9, ..Layout::default() },
        Layout { indent: "\t\t".into(), newline: "\r\n".into(), base_indent: 40, ..Layout::default() },
    ] {
        let added = write(&meta, &registry, &aliases, &layout).unwrap().len() - least;
        let counted = layout.bytes(&meta, &aliases);
        assert!(added > 0 && added <= counted, "{added} bytes added, {counted} counted: {layout:?}");
    }
    let short = write(&meta, &registry, &aliases, &Layout { padding: Padding::Fill(least - 1), ..bare });
    assert_eq!(short, Err(XmpError::Length(least)));
}

#[test]
fn the_serialize_options_are_separate_bits() {
    assert_eq!(text("[OMIT, READ, COMPACT, PLAIN, THUMB, EXACT, ALIAS].join('|')"), "16|32|64|128|256|512|1024");
}
