//! File → Place of a text file (Text Import Options), an RTF file or a Word document: the text set
//! as area type.

use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_doc::source::with_free;
use vectorcraft_text_import::doc::PRLS_READ;

use crate::*;

include!("support/textimport.rs");

#[test]
fn doc_piece_properties_read_are_limited() {
    let mut s = session();
    let place = |s: &mut Session, doc: &Word97| {
        s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).map_err(|e| e.to_string())
    };
    let centered = |n: usize| prls(&[(0x2403, &[1])]).repeat(n);
    // One such list that 600 paragraphs take: more than 16 MB applied.
    let text: &'static str = "x\r".repeat(600).leak();
    let doc = Word97 { pieces: vec![(text, true)], prms: vec![prm1(0)], prcs: vec![centered(10_000)], ..Word97::default() };
    let e = place(&mut s, &doc).unwrap_err();
    assert!(e.contains("more than 16 MB of formatting properties"), "{e}");
    // A list with a sprmCIstdPermute, which depends on the text's style, that 600 runs take.
    let list = [prls(&[(0xCA31, &[7, 0, 10, 0, 10, 0, 10, 0])]), prls(&[(0x0835, &[1])]).repeat(10_000)].concat();
    let doc = Word97 { pieces: vec![(text, true)], prms: vec![prm1(0)], prcs: vec![list], ..Word97::default() };
    let e = place(&mut s, &doc).unwrap_err();
    assert!(e.contains("more than 16 MB of formatting properties"), "{e}");
    assert_eq!(s.doc().unwrap().history.undo.len(), 0, "failed places leave no undo step");
    // 600 lists of 30,000 bytes: more than 16 MB, which a file that long may have.
    let doc = Word97 { pieces: vec![("words\r", true)], prcs: vec![centered(10_000); 600], ..Word97::default() };
    // What is past one chunk's limit needs free memory, which only the app and the command line tool look up.
    with_free(Some(1 << 40), None, || place(&mut s, &doc)).unwrap();
    // A list of 10,000 character properties that 1,000 pieces name is read once.
    let mut pieces = vec![("x", true); 1_000];
    pieces.push(("\r", true));
    let doc = Word97 { pieces, prms: vec![prm1(0); 1_000], prcs: vec![prls(&[(0x0835, &[1])]).repeat(10_000)], ..Word97::default() };
    let bytes = vectorcraft_format::base64_encode(&doc.build());
    PRLS_READ.set(0);
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": bytes})).unwrap();
    let read = PRLS_READ.get();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    assert_eq!((t.runs.len(), t.runs[0].text.len(), t.runs[0].style.font_style.as_str()), (1, 1_000, "Bold"));
    assert!(read < 50_000, "{read} properties read");
}

#[test]
fn doc_styles_are_worked_out_once_however_many_paragraphs_use_them() {
    // Two chains of 32 styles, each with 21,000 character properties: paragraph styles 0 to 31
    // (the first 12 pt) and character styles 32 to 63 (the first italic).
    let filler = prls(&[(0x0835, &[0])]).repeat(21_000);
    let mut styles = vec![];
    for (stk, first, size) in [(1, 0u16, (0x4A43, &[24u8, 0][..])), (2, 32, (0x0836, &[1][..]))] {
        for i in first..first + 32 {
            let mut chpx = filler.clone();
            if i == first {
                chpx.extend(prls(&[size]));
            }
            styles.push(Some((stk, if i == first { 0x0FFF } else { i - 1 }, vec![], chpx)));
        }
    }
    // `hidden` hidden paragraphs in the last paragraph style with the last character style, then
    // one shown; the Prls read placing it.
    let mut s = session();
    let mut place_hidden = |hidden: u32| {
        let text: &'static str = format!("{}x\r", "\r".repeat(hidden as usize)).leak();
        let doc = Word97 {
            pieces: vec![(text, true)],
            chpx: vec![(0, hidden, prls(&[(0x4A30, &[63, 0]), (0x083C, &[1])])), (hidden, hidden + 2, prls(&[(0x4A30, &[63, 0])]))],
            papx: vec![(hidden + 1, 31, vec![])],
            styles: styles.clone(),
            ..Word97::default()
        }
        .build();
        PRLS_READ.set(0);
        let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc)})).unwrap();
        let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
        let NodeKind::Text(t) = &n.kind else { panic!("not type") };
        assert_eq!((t.runs.len(), t.runs[0].text.as_str(), t.runs[0].style.font_style.as_str(), t.runs[0].style.size), (1, "x", "Italic", 12.0));
        PRLS_READ.get()
    };
    let one = place_hidden(1);
    let many = place_hidden(20_000);
    // The styles' own Prls: 21,000 in each of the 64, and the two first ones' sizes.
    let sheet = 64 * 21_000 + 2;
    assert!(one >= sheet && one < 2 * sheet, "each style's properties are read once: {one} Prls read, {sheet} in the styles");
    assert!(many <= one + 20_000, "20,000 more paragraphs read {} more Prls", many - one);
    // A chain of 34 paragraph styles, each based on the next; the last is 12 pt. Styles 31 and 0
    // both take its size.
    let mut styles: Vec<_> = (0..33u16).map(|i| Some((1, i + 1, vec![], vec![]))).collect();
    styles.push(Some((1, 0x0FFF, vec![], prls(&[(0x4A43, &[24, 0])]))));
    let doc = Word97 { pieces: vec![("a\rb\r", true)], papx: vec![(1, 31, vec![]), (3, 0, vec![])], styles, ..Word97::default() }.build();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc)})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    assert_eq!(t.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect::<Vec<_>>(), [("a\nb", 12.0)]);
}
