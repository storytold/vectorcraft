//! File Info read from a PDF: the information dictionary, the XMP packet, the packet's values
//! where both give a field, and the dictionary's alone where the packet can't be read.

use vectorcraft_doc::Document;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::*;

/// A one-page PDF whose trailer names an information dictionary with the entries `info`, and whose
/// catalog has a metadata stream holding `xmp`.
fn pdf(info: Option<&str>, xmp: Option<&str>) -> Vec<u8> {
    let x = first_extra(1);
    let mut extra = vec![];
    let mut catalog = String::new();
    if let Some(p) = xmp {
        catalog = format!("/Metadata {x} 0 R ");
        extra.push(format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{p}\nendstream", p.len()));
    }
    let info_at = x + extra.len();
    if let Some(i) = info {
        extra.push(format!("<< {i} >>"));
    }
    let objects: Vec<&str> = extra.iter().map(String::as_str).collect();
    let bytes = pdf_with_catalog(&[PdfPage::new(100.0, 100.0, "0 0 1 rg 10 10 50 50 re f")], &objects, &catalog, None);
    if info.is_none() {
        return bytes;
    }
    // The trailer follows the cross-reference table, so a longer trailer moves no object.
    let text = String::from_utf8(bytes).unwrap();
    text.replacen("/Root 1 0 R", &format!("/Root 1 0 R /Info {info_at} 0 R"), 1).into_bytes()
}

/// An XMP packet whose `rdf:RDF` holds `body`.
fn packet(body: &str) -> String {
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">{body}</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>"
    )
}

/// An `rdf:Description` declaring the namespaces File Info is read from, with `attrs` and `body`.
fn description(attrs: &str, body: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:xmpRights=\"http://ns.adobe.com/xap/1.0/rights/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" {attrs}>{body}</rdf:Description>"
    )
}

const INFO: &str = "/Author (Grace Hopper) /Subject <FEFF00430061007400610020006C006F0067> /Keywords (navy; compilers, , cobol) \
                    /CreationDate (D:20261005140300+02'00') /ModDate (D:20261006090000Z) /Title (Compiler manual)";

/// Unix seconds of 2026-10-05 12:03:00 UTC (14:03 at +02:00).
const CREATED: i64 = 1_791_201_780;
/// Unix seconds of 2026-10-06 09:00:00 UTC.
const MODIFIED: i64 = 1_791_277_200;

#[test]
fn the_information_dictionary_gives_file_info() {
    let f = file_info(&pdf(Some(INFO), None), None).unwrap();
    assert_eq!(
        f,
        FileInfo {
            title: Some("Compiler manual".into()),
            author: Some("Grace Hopper".into()),
            description: Some("Cata log".into()),
            keywords: Some(vec!["navy".into(), "compilers".into(), "cobol".into()]),
            created: Some(CREATED),
            modified: Some(MODIFIED),
            ..Default::default()
        }
    );
    assert_eq!(file_info(&pdf(None, None), None), Some(FileInfo::default()));
    // Strings without a byte order mark are PDFDocEncoding, which differs from Latin-1 in places.
    let info = r"/Author (Miles O\220Brien) /Subject (Caf\351 \204 \215Menu\216\222 \030 \240) /Keywords (\223le)";
    let f = file_info(&pdf(Some(info), None), None).unwrap();
    assert_eq!(f.author.as_deref(), Some("Miles O\u{2019}Brien"));
    assert_eq!(f.description.as_deref(), Some("Caf\u{E9} \u{2014} \u{201C}Menu\u{201D}\u{2122} \u{2D8} \u{20AC}"));
    assert_eq!(f.keywords, Some(vec!["\u{FB01}le".to_string()]));
}

#[test]
fn the_xmp_packet_gives_file_info() {
    let body = description(
        "xmpRights:Marked=\"False\" xmp:ModifyDate=\"2026-10-06T09:00:00.25Z\"",
        "<dc:title><rdf:Alt><rdf:li xml:lang=\"de\">Plakat</rdf:li><rdf:li xml:lang=\"x-default\">Poster</rdf:li></rdf:Alt></dc:title>\
         <dc:creator><rdf:Seq><rdf:li>Ada Lovelace</rdf:li><rdf:li>Charles Babbage</rdf:li></rdf:Seq></dc:creator>\
         <dc:description><rdf:Alt><rdf:li xml:lang=\"de\">Ein Plakat</rdf:li><rdf:li xml:lang=\"x-default\">A poster\nfor the fair</rdf:li></rdf:Alt></dc:description>\
         <dc:subject><rdf:Bag><rdf:li>fair</rdf:li><rdf:li> print </rdf:li><rdf:li></rdf:li></rdf:Bag></dc:subject>\
         <dc:rights><rdf:Alt><rdf:li xml:lang=\"en\">(c) 2026 Ada</rdf:li></rdf:Alt></dc:rights>\
         <xmpRights:WebStatement>https://example.com/rights</xmpRights:WebStatement>\
         <xmp:CreateDate>2026-10-05T14:03+02:00</xmp:CreateDate>",
    );
    let f = file_info(&pdf(None, Some(&packet(&body))), None).unwrap();
    assert_eq!(
        f,
        FileInfo {
            title: Some("Poster".into()),
            author: Some("Ada Lovelace, Charles Babbage".into()),
            author_title: None,
            description: Some("A poster\nfor the fair".into()),
            keywords: Some(vec!["fair".into(), "print".into()]),
            rating: None,
            copyright_notice: Some("(c) 2026 Ada".into()),
            copyright_url: Some("https://example.com/rights".into()),
            copyrighted: Some(false),
            created: Some(CREATED),
            modified: Some(MODIFIED),
        }
    );
    // Marked True is a copyrighted work; a URL can be written as an RDF resource; a date alone is
    // midnight UTC.
    let body = description(
        "xmpRights:Marked=\"True\"",
        "<xmpRights:WebStatement rdf:resource=\"https://example.com/terms\"/><xmp:CreateDate>2026-10-05</xmp:CreateDate>",
    );
    let f = file_info(&pdf(None, Some(&packet(&body))), None).unwrap();
    assert_eq!((f.copyrighted, f.created), (Some(true), Some(1_791_158_400)));
    assert_eq!(f.copyright_url.as_deref(), Some("https://example.com/terms"));
    // Qualified values give their `rdf:value` alone, without the qualifiers' text.
    let body = description(
        "xmlns:q=\"urn:example:qualifiers\"",
        "<dc:creator><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><rdf:value>Ada Lovelace</rdf:value><q:role>Author</q:role></rdf:li>\
         <rdf:li><rdf:Description rdf:value=\"Grace Hopper\" q:role=\"Editor\"/></rdf:li></rdf:Seq></dc:creator>\
         <xmp:CreateDate><rdf:Description><rdf:value>2026-10-05</rdf:value><q:source>scan</q:source></rdf:Description></xmp:CreateDate>",
    );
    let f = file_info(&pdf(None, Some(&packet(&body))), None).unwrap();
    assert_eq!((f.author.as_deref(), f.created), (Some("Ada Lovelace, Grace Hopper"), Some(1_791_158_400)));
}

#[test]
fn the_xmp_packet_wins_where_both_give_a_field() {
    // The packet gives the author, keywords (as `pdf:Keywords`) and the created date; the
    // dictionary still gives the description (the packet's is blank, and a description inside a
    // value is another resource's) and the modified date.
    let body = description(
        "",
        "<dc:creator><rdf:Seq><rdf:li>Ada Lovelace</rdf:li></rdf:Seq></dc:creator><pdf:Keywords>engines, notes</pdf:Keywords>\
         <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\"> </rdf:li></rdf:Alt></dc:description>\
         <h:History xmlns:h=\"urn:example:history\"><rdf:Seq><rdf:li><rdf:Description><dc:description>Nested</dc:description></rdf:Description></rdf:li></rdf:Seq></h:History>\
         <xmp:CreateDate>2026-10-07T00:00:00-05:30</xmp:CreateDate>",
    );
    let f = file_info(&pdf(Some(INFO), Some(&packet(&body))), None).unwrap();
    assert_eq!(f.author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(f.keywords, Some(vec!["engines".to_string(), "notes".into()]));
    assert_eq!(f.created, Some(1_791_331_200 + 5 * 3600 + 30 * 60));
    assert_eq!(f.description.as_deref(), Some("Cata log"));
    assert_eq!(f.modified, Some(MODIFIED));
    // The title is the packet's where it gives one (a blank `x-default` item leaves the next one),
    // else the dictionary's.
    assert_eq!(f.title.as_deref(), Some("Compiler manual"));
    let body =
        description("", "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\"> </rdf:li><rdf:li xml:lang=\"fr\">Manuel</rdf:li></rdf:Alt></dc:title>");
    let f = file_info(&pdf(Some(INFO), Some(&packet(&body))), None).unwrap();
    assert_eq!(f.title.as_deref(), Some("Manuel"));
}

/// `description` with `name` in place of its empty `rdf:about`.
fn about(name: &str, description: &str) -> String {
    description.replacen("rdf:about=\"\"", name, 1)
}

/// File Info is the file's own: a description that names another resource gives none of it, in a PDF and in
/// a metadata template.
#[test]
fn a_description_of_another_resource_gives_no_file_info() {
    let titled = |title: &str| description("", &format!("<dc:title>{title}</dc:title>"));
    let own = description("", "<dc:creator>Ada Lovelace</dc:creator>");
    for name in ["rdf:about=\"urn:example:part\"", "about=\"urn:example:part\"", "rdf:ID=\"part\"", "rdf:nodeID=\"part\""] {
        let xmp = packet(&format!("{}{own}", about(name, &titled("Part"))));
        let f = file_info(&pdf(Some(INFO), Some(&xmp)), None).unwrap();
        assert_eq!((f.title.as_deref(), f.author.as_deref()), (Some("Compiler manual"), Some("Ada Lovelace")), "{name}");
        let f = read_template(xmp.as_bytes()).unwrap();
        assert_eq!((f.title.as_deref(), f.author.as_deref()), (None, Some("Ada Lovelace")), "{name}");
    }
    // A packet that names its file in every description: those with the first `rdf:about` are the file's.
    let named = |name: &str, d: &str| about(&format!("rdf:about=\"{name}\""), d);
    let xmp = packet(&format!(
        "{}{}{}{}",
        about("rdf:nodeID=\"part\"", &titled("Part")),
        named("uuid:1", &description("", "<dc:rights>(c) 2026 Ada</dc:rights>")),
        named("uuid:2", &titled("Part")),
        named("uuid:1", &own)
    ));
    let f = file_info(&pdf(None, Some(&xmp)), None).unwrap();
    assert_eq!((f.copyright_notice.as_deref(), f.title, f.author.as_deref()), (Some("(c) 2026 Ada"), None, Some("Ada Lovelace")));
}

/// The Producer in an XMP packet is told by its namespace, as an attribute or an element, and only where
/// it is the file's own.
#[test]
fn the_producer_in_an_xmp_packet_is_told_by_its_namespace() {
    let written_here = |xmp: &str| crate::file_info::written_here(&crate::pages::open(&pdf(None, Some(xmp)), None).unwrap());
    let producer = "<pdf:Producer>VectorCraft</pdf:Producer>";
    let element = packet(&description("", producer));
    for (case, xmp) in [
        ("an element", element.clone()),
        ("an attribute", packet(&description("pdf:Producer=\"VectorCraft\"", ""))),
        ("another prefix", element.replace("xmlns:pdf", "xmlns:p").replace("pdf:", "p:")),
        ("white space round it", packet(&description("", "<pdf:Producer>\n VectorCraft\n</pdf:Producer>"))),
        ("no rdf:about", element.replace(" rdf:about=\"\"", "")),
        ("the file named", element.replace("rdf:about=\"\"", "rdf:about=\"uuid:1\"")),
        ("a namespace declared on it", element.replace("<pdf:Producer>", "<pdf:Producer xmlns:e=\"http://example.com/\">")),
    ] {
        assert!(written_here(&xmp), "{case}: {xmp}");
    }
    // A packet whose only `rdf:RDF` is inside another element.
    let nested = |d: &str| packet(d).replace("<rdf:RDF", "<e><rdf:RDF").replace("</rdf:RDF>", "</rdf:RDF></e>");
    let other = "<pdf:Producer>Another App</pdf:Producer>";
    let part = about("rdf:about=\"urn:example:part\"", &description("pdf:Producer=\"VectorCraft\"", ""));
    let inner = format!("<rdf:RDF>{}</rdf:RDF>", description("", producer));
    let own = packet(&description("", ""));
    for (case, xmp) in [
        ("another resource before the file's own", packet(&format!("{part}{}", description("", other)))),
        ("another resource beside the file's own without a Producer", packet(&format!("{part}{}", description("", "")))),
        ("a node alone", packet(&about("rdf:nodeID=\"part\"", &description("", producer)))),
        ("a packet in a value", packet(&description("", &format!("<dc:source>{inner}</dc:source>")))),
        (
            "a packet in an element before the file's own",
            own.replace("<rdf:RDF", &format!("<e xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">{inner}</e><rdf:RDF")),
        ),
        ("an element in a nested packet alone", nested(&description("", producer))),
        ("an attribute in a nested packet alone", nested(&description("pdf:Producer=\"VectorCraft\"", ""))),
        ("a language", element.replace("<pdf:Producer>", "<pdf:Producer xml:lang=\"en\">")),
        ("a qualifier", element.replace("<pdf:Producer>", "<pdf:Producer xmlns:e=\"http://example.com/\" e:by=\"Ada\">")),
        ("a structure with text", element.replace("<pdf:Producer>", "<pdf:Producer rdf:parseType=\"Resource\">")),
        ("a URI", packet(&description("", "<pdf:Producer rdf:resource=\"VectorCraft\"/>"))),
        ("a list", packet(&description("", "<pdf:Producer><rdf:Seq><rdf:li>VectorCraft</rdf:li></rdf:Seq></pdf:Producer>"))),
        ("a structure", packet(&description("", "<pdf:Producer><rdf:Description><dc:title>VectorCraft</dc:title></rdf:Description></pdf:Producer>"))),
        ("another namespace", element.replace("http://ns.adobe.com/pdf/1.3/", "http://example.com/")), // brand-ok: the XMP namespace the files use
        ("a comment", packet(&description("", &format!("<!-- {producer} -->{other}")))),
        ("in another value", packet(&description("", &format!("<dc:source><rdf:Description>{producer}</rdf:Description></dc:source>")))),
    ] {
        assert!(!written_here(&xmp), "{case}: {xmp}");
    }
    // File Info is still read from a nested packet.
    let f = file_info(&pdf(None, Some(&nested(&description("", "<dc:title>Manual</dc:title>")))), None).unwrap();
    assert_eq!(f.title.as_deref(), Some("Manual"));
    // The Producer of the information dictionary is taken where both give one.
    let both = pdf(Some("/Producer (Another App)"), Some(&element));
    assert!(!crate::file_info::written_here(&crate::pages::open(&both, None).unwrap()));
}

#[test]
fn an_unreadable_xmp_packet_leaves_the_information_dictionary() {
    let creator = "<dc:creator><rdf:Seq><rdf:li>Ada Lovelace</rdf:li></rdf:Seq></dc:creator>";
    let bad = [
        // Not well-formed.
        packet(&description("", creator)).replace("</rdf:RDF>", ""),
        // A document type declaration (roxmltree refuses a DTD by default).
        format!("<!DOCTYPE x [<!ENTITY a \"Ada\">]>{}", packet(&description("", creator))),
        // Not XML.
        "Ada Lovelace".to_string(),
        // Dates that aren't dates.
        packet(&description("xmp:CreateDate=\"2026-13-01\" xmp:ModifyDate=\"2026-10-05T24:00Z\"", "")),
        // Days their month doesn't have.
        packet(&description("xmp:CreateDate=\"2026-02-29\" xmp:ModifyDate=\"2026-04-31T10:00Z\"", "")),
    ];
    for xmp in bad {
        let f = file_info(&pdf(Some(INFO), Some(&xmp)), None).unwrap();
        assert_eq!(f.author.as_deref(), Some("Grace Hopper"), "{xmp}");
        assert_eq!((f.created, f.modified), (Some(CREATED), Some(MODIFIED)), "{xmp}");
    }
    // The dictionary's dates are checked the same way: 2026 has no February 29, 2024 has one.
    let f = file_info(&pdf(Some("/CreationDate (D:20260229) /ModDate (D:20240229)"), None), None).unwrap();
    assert_eq!((f.created, f.modified), (None, Some(1_709_164_800)));
    // A packet in UTF-16 reads.
    let utf16: Vec<u8> = packet(&description("", creator)).encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut bytes = pdf(None, Some(&"#".repeat(utf16.len())));
    let at = bytes.windows(utf16.len()).position(|w| w.iter().all(|b| *b == b'#')).unwrap();
    bytes.splice(at..at + utf16.len(), utf16);
    assert_eq!(file_info(&bytes, None).unwrap().author.as_deref(), Some("Ada Lovelace"));
    // A file that can't be read gives none.
    assert_eq!(file_info(b"%PDF-1.7\nnot a PDF", None), None);
}

/// The Producer in an XMP packet tells a file that this app wrote under its present name or its first one,
/// and not where the packet names it only in a comment or for the file that this one came from.
#[test]
fn the_producer_in_an_xmp_packet_is_a_name_of_this_app() {
    let element = |name: &str| format!("<pdf:Producer>{name}</pdf:Producer>");
    let ours = element("VectorCraft");
    let from = format!("<h:From xmlns:h=\"urn:example:history\"><rdf:Description>{ours}</rdf:Description></h:From>");
    for (case, body, here) in [
        ("the present name", ours.clone(), true),
        ("the first name", element("DrawCraft"), true),
        ("another app", element("Another App"), false),
        ("a comment alone", format!("<!-- {ours} -->"), false),
        ("the file it came from", from, false),
    ] {
        let file = crate::pages::open(&pdf(None, Some(&packet(&description("", &body)))), None).unwrap();
        assert_eq!(crate::file_info::written_here(&file), here, "{case}");
    }
}

/// A PDF/A file is told by the part of the standard in its XMP packet, as an attribute or an element, and
/// only where it is the file's own.
#[test]
fn a_pdf_a_file_is_told_by_its_xmp_packet() {
    let is_pdf_a = |xmp: Option<&str>| crate::file_info::is_pdf_a(&crate::pages::open(&pdf(None, xmp), None).unwrap());
    let namespace = "xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"";
    let element = description(namespace, "<pdfaid:part>2</pdfaid:part>");
    let of_a_part = format!("{}{}", about("rdf:about=\"urn:example:part\"", &element), description("", ""));
    for (case, body, told) in [
        ("an element", element.clone(), true),
        ("an attribute", description(&format!("{namespace} pdfaid:part=\"1\""), ""), true),
        ("another prefix", element.replace("pdfaid", "a"), true),
        ("another namespace", element.replace("www.aiim.org", "example.com"), false),
        ("another resource beside the file's own without a part", of_a_part, false),
        ("the namespace alone", description(namespace, ""), false),
        ("unknown part", description(namespace, "<pdfaid:part>unknown</pdfaid:part>"), false),
        ("part zero", description(namespace, "<pdfaid:part>0</pdfaid:part>"), false),
    ] {
        assert_eq!(is_pdf_a(Some(&packet(&body))), told, "{case}");
    }
    assert!(!is_pdf_a(None), "no packet");
}

#[test]
fn an_xmp_packet_nested_too_deep_leaves_the_information_dictionary() {
    // The creator's `rdf:li` is 6 deep (`x:xmpmeta`, `rdf:RDF`, `rdf:Description`, `dc:creator`,
    // `rdf:Seq`); `n` elements around its text nest the packet 6 + `n` deep.
    let nested = |n: usize| {
        let creator = format!("<dc:creator><rdf:Seq><rdf:li>{}Ada Lovelace{}</rdf:li></rdf:Seq></dc:creator>", "<a>".repeat(n), "</a>".repeat(n));
        packet(&description("", &creator))
    };
    let author = |xmp: &str| vectorcraft_testkit::with_stack(1 << 20, || file_info(&pdf(Some(INFO), Some(xmp)), None).unwrap().author);
    assert_eq!(author(&nested(250)).as_deref(), Some("Ada Lovelace"));
    assert_eq!(author(&nested(251)).as_deref(), Some("Grace Hopper"));
    // A million deep: 7 MB, within the longest packet read.
    let f = file_info(&pdf(Some(INFO), Some(&nested(1_000_000))), None).unwrap();
    assert_eq!(f.author.as_deref(), Some("Grace Hopper"));
    assert_eq!((f.created, f.modified), (Some(CREATED), Some(MODIFIED)));
    // Tags in comments, CDATA sections and processing instructions don't count.
    let tags = "<a>".repeat(300);
    let creator = format!("<!-- {tags} --><dc:creator><![CDATA[{tags}]]><?pi {tags}?><rdf:Seq><rdf:li>Ada Lovelace</rdf:li></rdf:Seq></dc:creator>");
    assert_eq!(author(&packet(&description("", &creator))).as_deref(), Some("Ada Lovelace"));
}

#[test]
fn a_written_pdf_gives_its_file_info_back() {
    let mut d = Document::new(100.0, 100.0);
    d.title = "Fair poster".into();
    d.metadata.author = "Ada Lovelace".into();
    d.metadata.description = "A poster\nfor the fair".into();
    d.metadata.keywords = vec!["fair".into(), "print".into()];
    let bytes = export(&d, &PdfOptions { created: Some(CREATED), ..PdfOptions::uncompressed() }).unwrap();
    let f = file_info(&bytes, None).unwrap();
    assert_eq!(f.title.as_deref(), Some("Fair poster"));
    assert_eq!(f.author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(f.description.as_deref(), Some("A poster\nfor the fair"));
    assert_eq!(f.keywords, Some(vec!["fair".to_string(), "print".into()]));
    assert_eq!((f.created, f.modified), (Some(CREATED), Some(CREATED)));
}

#[test]
fn a_written_pdf_carries_the_file_info_title_not_the_documents_name() {
    let mut d = Document::new(100.0, 100.0);
    d.title = "poster.svg".into();
    d.metadata.title = Some("Fair poster".into());
    let bytes = export(&d, &PdfOptions { created: Some(CREATED), ..PdfOptions::uncompressed() }).unwrap();
    assert_eq!(file_info(&bytes, None).unwrap().title.as_deref(), Some("Fair poster"));
    assert!(!String::from_utf8_lossy(&bytes).contains("poster.svg"));
}

#[test]
fn a_written_pdf_gives_its_copyright_back() {
    use vectorcraft_doc::CopyrightStatus;
    let notice = "(c) 2026 Ada & <Babbage>\r\nAll rights \"reserved\"";
    let url = "https://example.com/rights?a=1&b=2";
    for standard in [Standard::None, Standard::PdfA2b, Standard::PdfX1a, Standard::PdfX4] {
        for (status, marked) in
            [(CopyrightStatus::Copyrighted, Some(true)), (CopyrightStatus::PublicDomain, Some(false)), (CopyrightStatus::Unknown, None)]
        {
            let mut d = Document::new(100.0, 100.0);
            d.metadata.author = "Ada Lovelace".into();
            (d.metadata.copyright_status, d.metadata.copyright_notice, d.metadata.copyright_url) = (status, notice.into(), url.into());
            let mut o = PdfOptions { created: Some(CREATED), ..PdfOptions::uncompressed() };
            (o.settings.standard, o.settings.compatibility) = (standard, standard.version());
            let bytes = export(&d, &o).unwrap();
            let f = file_info(&bytes, None).unwrap();
            let what = format!("{standard:?} {status:?}");
            assert_eq!(f.copyright_notice.as_deref(), Some(notice), "{what}");
            assert_eq!(f.copyright_url.as_deref(), Some(url), "{what}");
            assert_eq!(f.copyrighted, marked, "{what}");
            // The writer's own properties stay readable beside them.
            assert_eq!((f.author.as_deref(), f.created), (Some("Ada Lovelace"), Some(CREATED)), "{what}");
            let t = String::from_utf8_lossy(&bytes);
            assert_eq!(t.contains("<pdfxid:GTS_PDFXVersion"), standard == Standard::PdfX4, "{what}: the PDF/X-4 identification");
            assert_eq!(import(&bytes).unwrap().artboards.len(), 1, "{what}: the file reads back");
        }
    }
    // A status alone is written; a document without any copyright gets none of the properties.
    let mut d = Document::new(100.0, 100.0);
    d.metadata.copyright_status = CopyrightStatus::PublicDomain;
    let f = file_info(&export(&d, &PdfOptions::uncompressed()).unwrap(), None).unwrap();
    assert_eq!((f.copyrighted, f.copyright_notice, f.copyright_url), (Some(false), None, None));
    let bytes = export(&Document::new(100.0, 100.0), &PdfOptions::uncompressed()).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("xmpRights") && !String::from_utf8_lossy(&bytes).contains("dc:rights"));
    // Characters XML doesn't allow are left out, so the packet still reads.
    let mut d = Document::new(100.0, 100.0);
    (d.metadata.author, d.metadata.copyright_notice) = ("Ada".into(), "(c)\u{1} Ada\u{FFFF}".into());
    let f = file_info(&export(&d, &PdfOptions::uncompressed()).unwrap(), None).unwrap();
    assert_eq!((f.author.as_deref(), f.copyright_notice.as_deref()), (Some("Ada"), Some("(c) Ada")));
}

#[test]
fn a_metadata_template_gives_its_file_info_back() {
    let f = FileInfo {
        title: Some("Fair poster".into()),
        author: Some("Ada & <Lovelace>".into()),
        author_title: Some("Designer, \"lead\"".into()),
        description: Some("A poster\r\nfor the fair".into()),
        keywords: Some(vec!["fair".into(), "print, large".into()]),
        rating: Some(4),
        copyright_notice: Some("(c) 2026 Ada".into()),
        copyright_url: Some("https://example.com/rights?a=1&b=2".into()),
        copyrighted: Some(true),
        ..Default::default()
    };
    let xmp = metadata_template(&f);
    assert!(xmp.starts_with("<?xpacket begin=") && xmp.trim_end().ends_with("<?xpacket end=\"w\"?>"), "{xmp}");
    assert_eq!(read_template(xmp.as_bytes()), Some(f));
    // A public-domain status writes Marked False; fields without a value and the dates are left out.
    let f = FileInfo { copyrighted: Some(false), author: Some("  ".into()), created: Some(CREATED), ..Default::default() };
    let xmp = metadata_template(&f);
    assert!(!xmp.contains("dc:creator") && !xmp.contains("CreateDate") && xmp.contains("<xmpRights:Marked>False</xmpRights:Marked>"), "{xmp}");
    assert_eq!(read_template(xmp.as_bytes()), Some(FileInfo { copyrighted: Some(false), ..Default::default() }));
    // The template is the PDF packet's format: a PDF whose metadata stream holds one reads the same.
    let f = FileInfo { author: Some("Ada".into()), author_title: Some("Editor".into()), rating: Some(2), ..Default::default() };
    let read = file_info(&pdf(None, Some(&metadata_template(&f))), None).unwrap();
    assert_eq!((read.author, read.author_title, read.rating), (f.author, f.author_title, f.rating));
}

#[test]
fn a_metadata_template_reads_ratings_and_refuses_what_is_not_xmp() {
    let rated = |r: &str| read_template(packet(&description(&format!("xmp:Rating=\"{r}\""), "")).as_bytes()).unwrap().rating;
    assert_eq!([rated("0"), rated("5"), rated("3.0"), rated(" 2 ")], [Some(0), Some(5), Some(3), Some(2)]);
    // A rejected file's -1, fractions, ratings past 5 and words are left out.
    assert_eq!([rated("-1"), rated("2.5"), rated("6"), rated("high")], [None; 4]);
    // XML without `rdf:RDF`, text and a packet that isn't well-formed are not templates.
    assert_eq!(read_template(b"<root><title>Poster</title></root>"), None);
    assert_eq!(read_template(b"Ada Lovelace"), None);
    assert_eq!(read_template(packet("<rdf:Description>").as_bytes()), None);
    // An XMP packet with no File Info is a template with no fields.
    assert_eq!(read_template(packet("").as_bytes()), Some(FileInfo::default()));
    // Longer than the longest template read, it is refused without being parsed.
    let long = packet(&description("", &" ".repeat(MAX_TEMPLATE_BYTES)));
    assert_eq!(read_template(long.as_bytes()), None);
}
