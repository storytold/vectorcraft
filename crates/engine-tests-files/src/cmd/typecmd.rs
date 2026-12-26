use serde_json::{Value, json};
use vectorcraft_doc::{Document, Justify, NodeId, NodeKind, RubyAlign, RubyPosition, RubySpan, TextObject};
use vectorcraft_engine::{EngineError, Session};

mod area_tests;
mod block_tests;
mod noop_tests;
mod realign;

mod ruby_tests {
    use super::*;

    fn session_with_text() -> (Session, u64) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "漢字です", "size": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        (s, id)
    }

    fn text_of(s: &Session, id: u64) -> &TextObject {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text object") };
        t
    }

    #[test]
    fn ruby_command_sets_reports_removes_and_survives_undo() {
        let (mut s, id) = session_with_text();
        let r = s.execute("type.ruby", &json!({"text": "かんじ", "start": 0, "end": 6})).unwrap();
        assert_eq!(r["ruby"][0]["start"], 0);
        assert_eq!(r["ruby"][0]["end"], 6);
        assert_eq!(r["ruby"][0]["text"], "かんじ");
        let t = text_of(&s, id);
        assert_eq!(t.ruby.len(), 1);
        assert_eq!(t.ruby[0].position, RubyPosition::Above);
        assert_eq!(t.ruby[0].align, RubyAlign::Center);
        assert!(t.ruby[0].overhang);
        assert!(t.cached_bounds.unwrap().height() > 20.0, "bounds cover the ruby");
        // Options, and a new reading over the range replaces the old one.
        s.execute("type.ruby", &json!({"text": "かん", "start": 0, "end": 3, "position": "below", "align": "end", "size": 80, "overhang": false}))
            .unwrap();
        let t = text_of(&s, id);
        assert_eq!(t.ruby.len(), 1);
        assert_eq!(t.ruby[0].position, RubyPosition::Below);
        assert_eq!(t.ruby[0].align, RubyAlign::End);
        assert!((t.ruby[0].size_percent - 80.0).abs() < 1e-9 && !t.ruby[0].overhang);
        // Remove takes the ruby off the range; Undo brings it back.
        let r = s.execute("type.ruby", &json!({"remove": true, "start": 0, "end": 6})).unwrap();
        assert_eq!(r["ruby"].as_array().map(Vec::len), Some(0));
        assert!(text_of(&s, id).ruby.is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text_of(&s, id).ruby.len(), 1);
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(text_of(&s, id).ruby.is_empty());
        // Bad input changes nothing.
        for p in [
            json!({"start": 0, "end": 6}),
            json!({"text": "あ", "size": 0}),
            json!({"text": "あ", "size": 101}),
            json!({"text": "あ", "position": "sideways"}),
            json!({"text": "あ", "align": "lean"}),
        ] {
            assert!(s.execute("type.ruby", &p).is_err(), "{p}");
        }
        assert!(text_of(&s, id).ruby.is_empty());
    }

    /// #3458: `optionsOnly` sets the option on every reading the range touches, each keeping its
    /// reading and its range, so two readings that overlap stay apart; the options it does not give
    /// keep their values, and a new reading still replaces the ones it runs into.
    #[test]
    fn ruby_options_only_keeps_every_reading() {
        let (mut s, id) = session_with_text();
        // A file can carry readings that overlap; `type.ruby` with a reading would replace them.
        {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text object") };
            t.ruby = vec![RubySpan::new(0, 3, "かん"), RubySpan::new(0, 6, "かんじ")];
        }
        s.execute("type.ruby", &json!({"start": 0, "end": 6, "optionsOnly": true, "align": "end"})).unwrap();
        let t = text_of(&s, id);
        assert_eq!(t.ruby.len(), 2, "both readings stay: {:?}", t.ruby);
        assert_eq!([t.ruby[0].align, t.ruby[1].align], [RubyAlign::End, RubyAlign::End]);
        assert_eq!((t.ruby[0].start, t.ruby[0].end, t.ruby[0].text.as_str()), (0, 3, "かん"));
        assert_eq!((t.ruby[1].start, t.ruby[1].end, t.ruby[1].text.as_str()), (0, 6, "かんじ"));
        assert!(t.ruby.iter().all(|r| (r.size_percent - 50.0).abs() < 1e-9), "an option not given stays");
        // Only the reading the range touches takes a size; one undo step puts it back.
        s.execute("type.ruby", &json!({"start": 3, "end": 6, "optionsOnly": true, "size": 30})).unwrap();
        let t = text_of(&s, id);
        assert!((t.ruby[1].size_percent - 30.0).abs() < 1e-9);
        assert!((t.ruby[0].size_percent - 50.0).abs() < 1e-9, "the reading outside the range keeps its size");
        assert_eq!(t.ruby[0].align, RubyAlign::End, "the size edit keeps the alignment");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!((text_of(&s, id).ruby[1].size_percent - 50.0).abs() < 1e-9);
        // A new reading still replaces the ones it runs into, and `optionsOnly` refuses a reading.
        assert!(s.execute("type.ruby", &json!({"start": 0, "end": 6, "optionsOnly": true, "text": "あ"})).is_err());
        s.execute("type.ruby", &json!({"start": 0, "end": 3, "text": "かん"})).unwrap();
        assert_eq!(text_of(&s, id).ruby.len(), 1);
    }

    #[test]
    fn typed_text_before_a_ruby_moves_it() {
        let (mut s, id) = session_with_text();
        s.execute("type.ruby", &json!({"text": "かんじ", "start": 0, "end": 6})).unwrap();
        s.execute("text.editRange", &json!({"id": id, "start": 0, "end": 0, "insert": "あ"})).unwrap();
        let t = text_of(&s, id);
        assert_eq!((t.ruby[0].start, t.ruby[0].end), (3, 9), "the ruby follows the text");
        assert_eq!(t.plain_text(), "あ漢字です");
        // Setting all the text drops the old ruby (it isn't the same text any more).
        s.execute("text.setText", &json!({"id": id, "text": "新しい"})).unwrap();
        assert!(text_of(&s, id).ruby.is_empty());
    }

    /// Create Outlines keeps the ruby: one path per inked glyph of the base text and of the
    /// reading, each where the layout (and so the canvas) puts it.
    #[test]
    fn create_outlines_keeps_the_ruby_where_it_is_laid_out() {
        use kurbo::Shape;
        let (mut s, id) = session_with_text();
        s.execute("type.ruby", &json!({"text": "かんじ", "start": 0, "end": 6})).unwrap();
        let t = text_of(&s, id).clone();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let inked = |gs: &[vectorcraft_text::PositionedGlyph]| -> Vec<kurbo::Rect> {
            gs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf.transform_rect_bbox(g.outline.bounding_box())).collect()
        };
        let (base, ruby) = (inked(&lay.glyphs), inked(&lay.ruby));
        assert_eq!(ruby.len(), 3, "the reading's three kana have ink");
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let paths: Vec<kurbo::Rect> = d.node(NodeId(g)).unwrap().children().unwrap().iter().filter_map(|c| c.geometric_bounds()).collect();
        assert_eq!(paths.len(), base.len() + ruby.len(), "a path per glyph, the reading's included: {paths:?}");
        let near = |a: &kurbo::Rect, b: &kurbo::Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < 0.05);
        for r in &ruby {
            assert!(paths.iter().any(|p| near(p, r)), "the kana at {r:?} among {paths:?}");
        }
        // Undo brings the type back with its ruby.
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text_of(&s, id).ruby.len(), 1);
    }

    /// The outlines stack as the canvas paints type, run by run (`render`'s `TextGeom::run`): a
    /// run's reading goes right after its base glyphs, below the glyphs of the runs after it. Here
    /// the red 漢's wide reading hangs over the big blue 字.
    #[test]
    fn create_outlines_stacks_each_reading_with_its_run() {
        use kurbo::Shape;
        let (mut s, id) = session_with_text();
        s.execute("text.setText", &json!({"id": id, "text": "漢字"})).unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "fill": "#ff0000"})).unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "start": 3, "end": 6, "size": 60, "fill": "#0000ff"})).unwrap();
        s.execute("type.ruby", &json!({"text": "かんじかんじ", "start": 0, "end": 3, "size": 100})).unwrap();
        let t = text_of(&s, id).clone();
        assert_eq!(t.runs.len(), 2, "{:?}", t.runs);
        let (red, blue) = (t.runs[0].style.fill.clone(), t.runs[1].style.fill.clone());
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let ink = |gs: &mut dyn Iterator<Item = &vectorcraft_text::PositionedGlyph>| {
            gs.filter(|g| !g.outline.elements().is_empty()).map(|g| g.outline.bounding_box()).reduce(|a, b| a.union(b)).unwrap()
        };
        let (reading, big) = (ink(&mut lay.ruby.iter()), ink(&mut lay.glyphs.iter().filter(|g| g.run == 1)));
        assert!(reading.intersect(big).area() > 0.0, "the reading {reading:?} hangs over 字 {big:?}");
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let paints: Vec<String> = d
            .node(NodeId(g))
            .unwrap()
            .children()
            .unwrap()
            .iter()
            .map(|c| match c.appearance.fill().map(|f| &f.paint) {
                Some(p) if *p == red => "red".into(),
                Some(p) if *p == blue => "blue".into(),
                p => format!("{p:?}"),
            })
            .collect();
        // 漢 and its six kana, then 字 over them.
        let want: Vec<String> = ["red"; 7].into_iter().chain(["blue"]).map(String::from).collect();
        assert_eq!(paints, want);
    }

    /// Ruby is written to SVG and PDF with its text: SVG outlines the type where ruby is present
    /// (a reader's `<text>` can't place the reading), PDF differs when the ruby is there.
    #[test]
    fn ruby_reaches_svg_and_pdf_exports() {
        let (mut s, _) = session_with_text();
        let export = |s: &mut Session, params: Value| -> Vec<u8> {
            let r = s.execute("document.export", &params).unwrap();
            vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
        };
        let svg = |s: &mut Session| String::from_utf8(export(s, json!({"format": "svg"}))).unwrap();
        // The lines of the PDF without its dates and file ID, and without the editing data, which
        // hold the ruby whether the page draws it or not.
        let pdf = |s: &mut Session| -> Vec<String> {
            let file = export(s, json!({"format": "pdf", "compression": {"compressText": false}, "preserveEditing": false}));
            let text = String::from_utf8_lossy(&file);
            text.lines().filter(|line| !line.contains("Date") && !line.contains("/ID[")).map(str::to_owned).collect()
        };
        s.execute("type.ruby", &json!({"text": "かんじ", "start": 0, "end": 6})).unwrap();
        let (svg_ruby, pdf_ruby) = (svg(&mut s), pdf(&mut s));
        assert!(!svg_ruby.contains("<text"), "ruby type is outlined: {svg_ruby}");
        assert!(!pdf_ruby.is_empty());
        s.execute("type.ruby", &json!({"remove": true})).unwrap();
        let (svg_plain, pdf_plain) = (svg(&mut s), pdf(&mut s));
        assert!(svg_plain.contains("<text"), "without ruby the type stays live text: {svg_plain}");
        assert_ne!(svg_ruby, svg_plain, "the SVG carries the ruby");
        assert_ne!(pdf_ruby, pdf_plain, "the PDF carries the ruby");
        // Both files have outlined base text, so only the glyphs of the readings can differ.
        let mut read = |ruby: &str| {
            s.execute("type.ruby", &json!({"text": ruby, "start": 0, "end": 6})).unwrap();
            pdf(&mut s)
        };
        assert_ne!(read("abc"), read("xyz"), "the PDF draws the ruby");
    }

    #[test]
    fn ruby_survives_a_native_round_trip() {
        let (mut s, id) = session_with_text();
        s.execute("type.ruby", &json!({"text": "かんじ", "start": 0, "end": 6, "position": "below", "size": 40})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let bytes = vectorcraft_format::save(&doc, false);
        let back = vectorcraft_format::load(&bytes).unwrap();
        let NodeKind::Text(t) = &back.node(NodeId(id)).unwrap().kind else { panic!("text") };
        assert_eq!(t.ruby.len(), 1);
        assert_eq!((t.ruby[0].start, t.ruby[0].end), (0, 6));
        assert_eq!(t.ruby[0].text, "かんじ");
        assert_eq!(t.ruby[0].position, RubyPosition::Below);
        assert!((t.ruby[0].size_percent - 40.0).abs() < 1e-9);
        // The loaded type lays the reading out too.
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        assert!(!lay.ruby.is_empty());
    }
}
