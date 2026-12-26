mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::{NodeId, Session};

    include!("../../../engine/src/tests/support/cmd/textwrap/tests.rs");

    /// Invalid explicit ids must not turn a requested multi-object edit into a partial one.
    #[test]
    fn text_wrap_commands_reject_malformed_target_lists_without_editing() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();

        let before = s.doc().unwrap().history.undo.len();
        for command in ["object.textWrap.make", "object.textWrap.release", "object.textWrap.options"] {
            for ids in [json!([id, "invalid"]), json!([id, 99999]), json!({"not": "an array"})] {
                let e = s.execute(command, &json!({"ids": ids, "offset": 12})).unwrap_err().to_string();
                assert!(e.contains("id") || e.contains("array"), "{command}: {e}");
                assert_eq!(s.doc().unwrap().history.undo.len(), before, "{command} added history on error");
                assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_none());
                assert!(s.doc().unwrap().doc.node(NodeId(other)).unwrap().extras().wrap.is_none());
            }
        }

        s.execute("object.textWrap.make", &json!({"ids": [id]})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_some());
        assert!(s.doc().unwrap().doc.node(NodeId(other)).unwrap().extras().wrap.is_none());
        s.execute("object.textWrap.options", &json!({"ids": [id], "offset": 12})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.unwrap().offset, 12.0);
        s.execute("object.textWrap.release", &json!({"ids": [id]})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_none());
    }

    #[test]
    fn area_type_wraps_around_objects_above_and_follows_edits() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = "word ".repeat(200);
        let t = s.execute("text.create", &json!({"x": 0, "y": 0, "text": text, "size": 12, "area": {"width": 400, "height": 400}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let plain = lines(&s, t);
        assert!(plain.iter().all(|l| l.1 > 300.0));
        // A square over the left half of the frame: lines next to it start right of it (+6 pt offset).
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let wrapped = lines(&s, t);
        assert!(wrapped.iter().any(|l| l.0 >= 205.0), "{wrapped:?}");
        assert!(wrapped.iter().filter(|l| l.0 < 1.0).count() >= 2);
        // Moving the wrap object away re-flows the text.
        s.execute("object.move", &json!({"dx": 500, "dy": 0})).unwrap();
        assert!(lines(&s, t).iter().all(|l| l.0 < 1.0));
        s.execute("object.move", &json!({"dx": -500, "dy": 0})).unwrap();
        // Options round-trip; Invert Wrap keeps text inside the object only.
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(6.0));
        s.execute("object.textWrap.options", &json!({"invert": true, "offset": 0})).unwrap();
        let inside = lines(&s, t);
        assert!(inside.iter().all(|l| l.1 <= 200.0 + 1e-6), "{inside:?}");
        // Release: back to the plain layout.
        s.execute("object.textWrap.release", &json!({})).unwrap();
        assert_eq!(lines(&s, t), plain);
        // Objects below the text don't wrap it.
        let below = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [below]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        assert_eq!(lines(&s, t), plain);
    }

    /// Make Clipping Mask with a group on top clips to where the members overlap, and text wraps
    /// around the clip group by that overlap: the lines beside it run on over the rest of each
    /// member, and moving the clip group moves them.
    #[test]
    fn text_wraps_a_clip_group_by_where_its_clipping_members_overlap() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let mut rectangle = |x: i32, width: i32| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap()
        };
        // The members cover the whole width of the frame and share x 200 to 250.
        let (art, left, right) = (rectangle(0, 400), rectangle(0, 250), rectangle(200, 200));
        s.execute("select.set", &json!({"ids": [left, right]})).unwrap();
        let mask = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
        let clip = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [clip]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        // The lines that start at the left edge of the frame and end 6 pt before `x`.
        let up_to = |s: &Session, x: f64| lines(s, t).iter().filter(|l| l.0 < 1.0 && (l.1 - (x - 6.0)).abs() < 0.01).count();
        assert!(up_to(&s, 200.0) >= 2, "{:?}", lines(&s, t));
        s.execute("object.move", &json!({"dx": 100, "dy": 0})).unwrap();
        assert_eq!(up_to(&s, 200.0), 0);
        assert!(up_to(&s, 300.0) >= 2, "{:?}", lines(&s, t));
    }

    /// Text Wrap on the clipping path itself goes around where its members overlap for as long as it
    /// is the clipping path. After Release Clipping Mask it goes around the members again.
    #[test]
    fn text_wraps_a_clipping_path_with_its_own_options_by_the_overlap() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let mut rectangle = |x: i32, width: i32| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap()
        };
        // The members cover x 100 to 400 and share x 200 to 250.
        let (art, left, right) = (rectangle(0, 400), rectangle(100, 150), rectangle(200, 200));
        s.execute("select.set", &json!({"ids": [left, right]})).unwrap();
        let mask = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [mask]})).unwrap();
        // The lines that start at the left edge of the frame and end 6 pt before `x`.
        let up_to = |s: &Session, x: f64| lines(s, t).iter().filter(|l| l.0 < 1.0 && (l.1 - (x - 6.0)).abs() < 0.01).count();
        assert!(up_to(&s, 100.0) >= 2, "{:?}", lines(&s, t));
        s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        assert_eq!(up_to(&s, 100.0), 0, "{:?}", lines(&s, t));
        assert!(up_to(&s, 200.0) >= 2, "{:?}", lines(&s, t));
        s.execute("object.clippingMask.release", &json!({})).unwrap();
        assert_eq!(up_to(&s, 200.0), 0, "{:?}", lines(&s, t));
        assert!(up_to(&s, 100.0) >= 2, "{:?}", lines(&s, t));
    }

    /// A negative offset from Text Wrap Options lets the lines beside a wrap object run that far
    /// into it, the options report it, and one undo puts back the offset before it.
    #[test]
    fn text_wrap_options_negative_offset_reflows_and_round_trips() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = s
            .execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": -50, "y": 50, "width": 250, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let beside = |s: &Session| lines(s, t).into_iter().filter(|l| l.0 > 1.0).map(|l| l.0).collect::<Vec<_>>();
        assert!(!beside(&s).is_empty() && beside(&s).iter().all(|x| (x - 206.0).abs() < 1e-6), "{:?}", beside(&s));
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": -20})).unwrap()["offset"], json!(-20.0));
        assert!(!beside(&s).is_empty() && beside(&s).iter().all(|x| (x - 180.0).abs() < 1e-6), "{:?}", beside(&s));
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(-20.0));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(6.0));
        assert!(beside(&s).iter().all(|x| (x - 206.0).abs() < 1e-6), "{:?}", beside(&s));
        // An offset of -1000 lets the text through the whole object.
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": -1000})).unwrap()["offset"], json!(-1000.0));
        assert!(lines(&s, t).iter().all(|l| l.0 < 1.0 && l.1 > 300.0));
    }

    /// An offset that is not a number or lies outside -1000 to 1000 pt, or an invert that is not
    /// true or false, is an error for Make and Options, and leaves the options and the history as
    /// they were. A null is refused the same way. Omitted values take the default, and the range's
    /// ends are accepted.
    #[test]
    fn text_wrap_commands_refuse_bad_offsets_and_inverts_without_editing() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let wrap = |s: &Session| s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap;
        let undo = |s: &Session| s.doc().unwrap().history.undo.len();
        let refused = [
            (json!({"offset": "12"}), "`offset` must be a number"),
            (json!({"offset": true}), "`offset` must be a number"),
            (json!({"offset": [12]}), "`offset` must be a number"),
            (json!({"offset": {"pt": 12}}), "`offset` must be a number"),
            (json!({"offset": 1000.5}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": -1000.5}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": 5000}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": 12, "invert": "true"}), "`invert` must be true or false"),
            (json!({"offset": 12, "invert": 1}), "`invert` must be true or false"),
            (json!({"offset": null}), "`offset` must be a number, not null"),
            (json!({"offset": 12, "invert": null}), "`invert` must be true or false"),
            (json!({"invert": "false"}), "`invert` must be true or false"),
        ];
        let start = undo(&s);
        for (p, msg) in &refused {
            let e = s.execute("object.textWrap.make", p).unwrap_err().to_string();
            assert!(e.contains(msg), "make {p}: {e}");
            assert!(wrap(&s).is_none(), "make {p} made a wrap");
            assert_eq!(undo(&s), start, "make {p} added history");
        }
        // Omitted values: Make's 6 pt default.
        s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(wrap(&s), Some(vectorcraft_doc::TextWrap { offset: 6.0, invert: false }));
        s.execute("object.textWrap.options", &json!({"offset": 40, "invert": true})).unwrap();
        let before = undo(&s);
        for (p, msg) in &refused {
            let e = s.execute("object.textWrap.options", p).unwrap_err().to_string();
            assert!(e.contains(msg), "options {p}: {e}");
            assert_eq!(wrap(&s), Some(vectorcraft_doc::TextWrap { offset: 40.0, invert: true }), "options {p}");
            assert_eq!(undo(&s), before, "options {p} added history");
        }
        // No options read the current ones without an undo step; one left out keeps its value.
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap(), json!({"offset": 40.0, "invert": true}));
        assert_eq!(undo(&s), before);
        assert_eq!(s.execute("object.textWrap.options", &json!({"invert": false})).unwrap(), json!({"offset": 40.0, "invert": false}));
        // The range's ends are accepted by both commands.
        for (command, offset) in
            [("object.textWrap.options", 1000), ("object.textWrap.options", -1000), ("object.textWrap.make", 1000), ("object.textWrap.make", -1000)]
        {
            s.execute(command, &json!({ "offset": offset })).unwrap();
            assert_eq!(wrap(&s).unwrap().offset, f64::from(offset), "{command} {offset}");
        }
        // A stored offset outside the range (from a file) is kept when only Invert Wrap changes.
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(id)).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 5000.0, invert: false });
        assert_eq!(s.execute("object.textWrap.options", &json!({"invert": true})).unwrap(), json!({"offset": 5000.0, "invert": true}));
    }

    /// Make with the wrap object and the area type below it selected together wraps the type: the
    /// type is the text to wrap, not another wrap object (#3211).
    #[test]
    fn make_with_the_area_type_selected_wraps_it() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        let c = ellipse(&mut s);
        s.execute("select.set", &json!({"ids": [c, t]})).unwrap();
        let r = s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(r, json!({"ids": [c]}), "{r}");
        assert!(wrap_of(&s, c).is_some());
        assert!(wrap_of(&s, t).is_none(), "the area type became a wrap object");
        assert_ne!(lines(&s, t), plain, "the area type did not wrap");
        // Make again with the same options changes nothing and records no undo step.
        let steps = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("object.textWrap.make", &json!({})).unwrap(), json!({"ids": [c]}));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        // Text Wrap Options with both still selected sets the wrap object's options only, and the
        // type keeps wrapping; the same options again record no undo step.
        let wrapped = lines(&s, t);
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": 30})).unwrap()["offset"], json!(30.0));
        assert_eq!(wrap_of(&s, c).map(|w| w.offset), Some(30.0));
        assert!(wrap_of(&s, t).is_none(), "Options made the area type a wrap object");
        assert_ne!(lines(&s, t), wrapped, "the type did not follow the new offset");
        assert_ne!(lines(&s, t), plain);
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("object.textWrap.options", &json!({"offset": 30})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        s.execute("edit.undo", &json!({})).unwrap();
        // One undo takes the wrap off again.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(wrap_of(&s, c).is_none());
        assert_eq!(lines(&s, t), plain);
    }

    /// Auto Size type in a group with a text wrap flows around the wrap object above it in the group
    /// and its frame grows. The type below the group flows around the frame as it is then.
    #[test]
    fn auto_size_type_in_a_wrapped_group_follows_the_objects_there() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let below = area_type(&mut s);
        let words = json!({"x": 100, "y": 50, "text": "word ".repeat(30), "size": 12, "area": {"width": 100, "height": 100}});
        let t = s.execute("text.create", &words).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        s.execute("text.areaOptions", &json!({"fit": "autoHeight"})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 500, "y": 0, "width": 50, "height": 500})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [r]})).unwrap();
        s.execute("select.set", &json!({"ids": [t, r]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [group]})).unwrap();
        let height = |s: &Session| s.doc().unwrap().doc.node(NodeId(t)).unwrap().geometric_bounds().unwrap().height();
        let (tall, around) = (height(&s), lines(&s, below));
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.move", &json!({"dx": -400, "dy": 0})).unwrap();
        assert!(height(&s) > tall + 12.0, "{} is not taller than {tall}", height(&s));
        assert_ne!(lines(&s, below), around);
        // Every wrap shape is the one the finished layout gives.
        let mut resolved = (*s.doc().unwrap().doc).clone();
        assert_eq!(vectorcraft_doc::text::resolve_wrap(None, &mut resolved), vec![]);
    }

    #[test]
    fn text_flows_on_both_sides_of_a_centred_object() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = s
            .execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let r = s.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let Some(NodeKind::Text(tx)) = s.doc().unwrap().doc.node(NodeId(t)).map(|n| n.kind.clone()) else { panic!() };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &tx);
        // Beside the circle each line band holds two lines: left of it and right of it.
        let beside: Vec<_> = lay.lines.iter().filter(|l| l.baseline > 120.0 && l.baseline < 180.0).collect();
        assert!(
            beside.iter().any(|l| l.avail.1 < 150.0) && beside.iter().any(|l| l.avail.0 > 250.0),
            "{:?}",
            beside.iter().map(|l| l.avail).collect::<Vec<_>>()
        );
        let left = beside.iter().find(|l| l.avail.1 < 150.0).unwrap();
        assert!(beside.iter().any(|l| l.avail.0 > 250.0 && (l.baseline - left.baseline).abs() < 1e-9), "same baseline on both sides");
        // Reading order: the right-hand line follows the left-hand one.
        let li = lay.lines.iter().position(|l| std::ptr::eq(l, *left)).unwrap();
        assert!(lay.lines[li + 1].avail.0 > 250.0);
    }
}
