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

    const WRAP: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: false };
    const OTHER: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 2.0, invert: false };
    const INVERTED: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 12.0, invert: true };

    /// A new document with area type at the bottom, that type and its lines.
    fn type_page() -> (Session, u64, Vec<(f64, f64)>) {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        (s, t, plain)
    }

    fn square(s: &mut Session) -> u64 {
        run(s, "shape.rectangle", json!({"x": 20, "y": 110, "width": 60, "height": 60}))["id"].as_u64().unwrap()
    }

    /// Selects `ids` and runs `command`, giving the object it reports as `id` or first in `ids`.
    fn apply(s: &mut Session, ids: &[u64], command: &str, p: &serde_json::Value) -> Option<u64> {
        run(s, "select.set", json!({ "ids": ids }));
        let r = run(s, command, p.clone());
        r["id"].as_u64().or_else(|| r["ids"][0].as_u64())
    }

    fn wrap_each(s: &mut Session, wraps: &[(u64, Option<vectorcraft_doc::TextWrap>)]) {
        for (id, wrap) in wraps {
            if let Some(w) = wrap {
                run(s, "object.textWrap.make", json!({"ids": [id], "offset": w.offset, "invert": w.invert}));
            }
        }
    }

    /// The commands that make a live object or compound path of one or more objects: each with its
    /// params and the command that releases what it makes.
    fn live_commands() -> Vec<(&'static str, serde_json::Value, &'static str)> {
        vec![
            ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}), "object.envelope.release"),
            ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}), "object.envelope.release"),
            ("object.repeat.radial", json!({"instances": 4}), "object.repeat.release"),
            ("object.repeat.grid", json!({"rows": 2, "cols": 2}), "object.repeat.release"),
            ("object.repeat.mirror", json!({}), "object.repeat.release"),
            ("livePaint.make", json!({}), "livePaint.release"),
            ("object.compoundPath.make", json!({}), "object.compoundPath.release"),
        ]
    }

    /// [`live_commands`] and those that need two objects.
    fn live_commands_of_two() -> Vec<(&'static str, serde_json::Value, &'static str)> {
        let mut commands = live_commands();
        commands.push(("object.blend.make", json!({"steps": 2}), "object.blend.release"));
        commands.push(("object.intertwine.make", json!({}), "object.intertwine.release"));
        commands
    }

    /// A live object or compound path made of one wrap object is the wrap object in its place, and
    /// Release leaves the options on the object where they began, with the lines of the type below as
    /// they were. One undo reverts each. Without a text wrap, neither command gives one.
    #[test]
    fn a_live_object_takes_the_text_wrap_of_its_source_and_release_gives_it_back() {
        for (command, p, release) in live_commands() {
            for wrap in [None, Some(WRAP)] {
                let name = format!("{command}, {wrap:?}");
                let (mut s, t, plain) = type_page();
                let id = ellipse(&mut s);
                wrap_each(&mut s, &[(id, wrap)]);
                let (before, around) = (above_type(&s), lines(&s, t));
                assert_eq!(around != plain, wrap.is_some(), "{name}: before");

                apply(&mut s, &[id], command, &p);
                let (ids, wraps) = above_type(&s);
                let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                assert_eq!(wraps, wrap.map(|w| (made, w)).into_iter().collect::<Vec<_>>(), "{name}");
                let live = lines(&s, t);
                assert_eq!(live != plain, wrap.is_some(), "{name}: made");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), (before.clone(), around.clone()), "{name}: undone");
                run(&mut s, "edit.redo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), ((ids.clone(), wraps.clone()), live.clone()), "{name}: redone");

                apply(&mut s, &[made], release, &json!({}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (before.1, around), "{name}: released");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), ((ids, wraps), live), "{name}: release undone");
            }
        }
    }

    /// A live object or compound path made of several objects has their text wrap options when they
    /// are the same. When they differ, or one object has none, it has none itself and the objects in
    /// it keep theirs. Release leaves the options and the lines of the type below as they began.
    #[test]
    fn a_live_object_takes_the_text_wrap_that_all_its_sources_have() {
        for (command, p, release) in live_commands_of_two() {
            for pair in [[Some(WRAP), Some(WRAP)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, Some(WRAP)]] {
                let name = format!("{command}, {pair:?}");
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
                let (own, around) = (above_type(&s).1, lines(&s, t));
                assert_ne!(around, plain, "{name}: before");

                apply(&mut s, &sources, command, &p);
                let (ids, wraps) = above_type(&s);
                let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                let same = pair[0] == pair[1];
                assert_eq!(wraps, if same { vec![(made, WRAP)] } else { own.clone() }, "{name}");
                assert_eq!(lines(&s, t) != plain, same, "{name}: made");

                apply(&mut s, &[made], release, &json!({}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (own, around), "{name}: released");
            }
        }
    }

    /// Release gives the objects the text wrap options the live object or compound path has then: those
    /// set since it was made, and none after Release Text Wrap.
    #[test]
    fn release_gives_the_text_wrap_a_live_object_was_given_since() {
        for (command, p, release) in live_commands_of_two() {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            apply(&mut s, &sources, command, &p);
            let made = above_type(&s).0[0];

            run(&mut s, "object.textWrap.options", json!({"ids": [made], "offset": 20}));
            apply(&mut s, &[made], release, &json!({}));
            let changed = vectorcraft_doc::TextWrap { offset: 20.0, ..WRAP };
            assert_eq!(above_type(&s).1, sources.map(|id| (id, changed)), "{command}");
            assert_ne!(lines(&s, t), plain, "{command}");

            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
            assert_eq!(lines(&s, t), plain, "{command}: no text wrap");
            apply(&mut s, &[made], release, &json!({}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{command}: released without a text wrap");
        }
    }

    /// The result of a Pathfinder command, an expanded compound shape, a new symbol's instance and a
    /// rasterized image have the text wrap options that all the objects they are made of have, also
    /// when these are the members of one group, and none when the options differ or one object has
    /// none.
    #[test]
    fn a_combined_object_takes_the_text_wrap_that_all_its_sources_have() {
        let commands = [
            ("object.pathfinder.unite", json!({})),
            ("object.pathfinder.divide", json!({})),
            ("object.compoundShape.expand", json!({})),
            ("symbol.new", json!({})),
            ("object.rasterize", json!({"ppi": 72})),
        ];
        let pairs = [[Some(WRAP), Some(WRAP)], [Some(INVERTED), Some(INVERTED)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, None]];
        for (command, p) in commands {
            for pair in pairs {
                for grouped in [false, true] {
                    let name = format!("{command}, {pair:?}, grouped {grouped}");
                    let (mut s, t, plain) = type_page();
                    let mut sources = vec![ellipse(&mut s), square(&mut s)];
                    wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
                    if command == "object.compoundShape.expand" {
                        apply(&mut s, &sources, "object.compoundShape.make", &json!({}));
                        sources = above_type(&s).0;
                    } else if grouped {
                        apply(&mut s, &sources, "object.group", &json!({}));
                        sources = above_type(&s).0;
                    }
                    let before = (above_type(&s), lines(&s, t));
                    assert_eq!(before.1 != plain, pair[0].is_some(), "{name}: before");

                    apply(&mut s, &sources, command, &p);
                    let (ids, wraps) = above_type(&s);
                    let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                    let shared = pair[0].filter(|_| pair[0] == pair[1]);
                    assert_eq!(wraps, shared.map(|w| (made, w)).into_iter().collect::<Vec<_>>(), "{name}");
                    assert_eq!(lines(&s, t) != plain, shared.is_some(), "{name}: after");
                    run(&mut s, "edit.undo", json!({}));
                    assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");
                }
            }
        }
    }

    /// Type wraps around the part of the art that Rasterize puts in its image: with `clipBounds` and
    /// `clippingMask`, it runs through the place of an object outside the rectangle.
    #[test]
    fn a_cropped_image_in_a_clip_group_has_the_text_wrap_of_the_art_in_it() {
        let (mut s, t, _) = type_page();
        let outside = run(&mut s, "shape.rectangle", json!({"x": 250, "y": 110, "width": 60, "height": 60}))["id"].as_u64().unwrap();
        let sources = [square(&mut s), outside];
        wrap_each(&mut s, &[(sources[0], Some(WRAP))]);
        let first = lines(&s, t);
        wrap_each(&mut s, &[(sources[1], Some(WRAP))]);
        assert_ne!(lines(&s, t), first);

        let p = json!({"ppi": 72, "clippingMask": true, "clipBounds": [0, 90, 150, 190]});
        let made = apply(&mut s, &sources, "object.rasterize", &p).unwrap();
        assert_eq!(above_type(&s), (vec![made], vec![(made, WRAP)]));
        let after = lines(&s, t);
        let near = |a: &(f64, f64), b: &(f64, f64)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        assert!(after.len() == first.len() && after.iter().zip(&first).all(|(a, b)| near(a, b)), "{after:?} for {first:?}");
    }

    /// A square of 170 pt at (`x`, 20) with a square hole of 60 pt in its middle.
    fn frame(s: &mut Session, x: i32) -> u64 {
        let ids = [(x, 20, 170), (x + 55, 75, 60)].map(|(x, y, side)| {
            let p = json!({"x": x, "y": y, "width": side, "height": side});
            run(s, "shape.rectangle", p)["id"].as_u64().unwrap()
        });
        apply(s, &ids, "object.pathfinder.minusFront", &json!({})).unwrap()
    }

    /// The path that Stencil Bridges makes has the text wrap options that all the objects it is made of
    /// have. The originals keep theirs in the hidden layer, where they move no type.
    #[test]
    fn a_bridged_stencil_takes_the_text_wrap_that_all_its_sources_have() {
        for pair in [[Some(WRAP), Some(WRAP)], [Some(INVERTED), Some(INVERTED)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, None]] {
            for keep in [true, false] {
                let name = format!("{pair:?}, keep {keep}");
                let (mut s, t, plain) = type_page();
                let sources = [frame(&mut s, 20), frame(&mut s, 210)];
                wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
                let before = (above_type(&s), lines(&s, t));
                assert_eq!(before.1 != plain, pair[0].is_some(), "{name}: before");

                let made = apply(&mut s, &sources, "addon.cutting.bridges", &json!({"width": 4, "keepOriginal": keep})).unwrap();
                let shared = pair[0].filter(|_| pair[0] == pair[1]);
                assert_eq!(above_type(&s), (vec![made], shared.map(|w| (made, w)).into_iter().collect::<Vec<_>>()), "{name}");
                assert_eq!(lines(&s, t) != plain, shared.is_some(), "{name}: after");
                if keep {
                    assert_eq!(sources.map(|id| wrap_of(&s, id)), pair, "{name}: originals");
                }
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");
            }
        }
    }

    /// A member of an Intertwine group that Stencil Bridges cuts with an object outside the group takes
    /// the group's text wrap options along: the path made has them, and so has the original it keeps.
    #[test]
    fn the_original_of_a_stencil_takes_the_text_wrap_of_the_group_it_leaves() {
        let (mut s, _, _) = type_page();
        let members = [frame(&mut s, 20), square(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &members.map(|id| (id, Some(WRAP))));
        let group = apply(&mut s, &members, "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]));
        let outside = frame(&mut s, 210);
        wrap_each(&mut s, &[(outside, Some(WRAP))]);

        let made = apply(&mut s, &[members[0], outside], "addon.cutting.bridges", &json!({"width": 4})).unwrap();
        assert_eq!(above_type(&s), (vec![group, made], vec![(group, WRAP), (made, WRAP)]));
        assert_eq!([members[0], outside].map(|id| wrap_of(&s, id)), [Some(WRAP); 2]);
    }

    /// Area type wraps around a masked object by the object's own options. Those of the mask do nothing
    /// while it is the mask, and Release Opacity Mask gives them back with it.
    #[test]
    fn a_masked_object_keeps_its_text_wrap_and_release_gives_the_mask_its_own() {
        for (own, mask) in [(Some(WRAP), Some(INVERTED)), (None, Some(WRAP)), (Some(INVERTED), None)] {
            let name = format!("object {own:?}, mask {mask:?}");
            let (mut s, t, plain) = type_page();
            let ids = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(ids[0], own)]);
            let around = lines(&s, t);
            assert_eq!(around != plain, own.is_some(), "{name}: the object alone");
            wrap_each(&mut s, &[(ids[1], mask)]);
            let before = (above_type(&s), lines(&s, t));

            apply(&mut s, &ids, "transparency.makeOpacityMask", &json!({}));
            let wrapped: Vec<_> = own.map(|w| (ids[0], w)).into_iter().collect();
            assert_eq!((above_type(&s), lines(&s, t)), ((vec![ids[0]], wrapped), around), "{name}: masked");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");

            run(&mut s, "edit.redo", json!({}));
            run(&mut s, "transparency.releaseOpacityMask", json!({"id": ids[0]}));
            let (released, wraps) = above_type(&s);
            let [object, art] = released[..] else { panic!("{name}: the object and the mask, got {released:?}") };
            let expected: Vec<_> = [(object, own), (art, mask)].into_iter().filter_map(|(id, w)| Some((id, w?))).collect();
            assert_eq!((object, wraps, lines(&s, t)), (ids[0], expected, before.1), "{name}: released");
        }
    }

    /// A member of an Intertwine group that becomes an opacity mask takes the group's text wrap options
    /// along, so Release Opacity Mask gives them back with it.
    #[test]
    fn a_mask_taken_out_of_a_group_has_its_text_wrap_when_it_is_released() {
        let (mut s, _, _) = type_page();
        let masked = ellipse(&mut s);
        let members = [ellipse(&mut s), square(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &members.map(|id| (id, Some(WRAP))));
        let group = apply(&mut s, &members, "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![masked, group], vec![(group, WRAP)]));

        apply(&mut s, &[masked, members[1]], "transparency.makeOpacityMask", &json!({}));
        assert_eq!(above_type(&s), (vec![masked, group], vec![(group, WRAP)]));
        run(&mut s, "transparency.releaseOpacityMask", json!({"id": masked}));
        let (ids, wraps) = above_type(&s);
        let [_, art, _] = ids[..] else { panic!("the object, the mask and the group, got {ids:?}") };
        assert_eq!((ids, wraps), (vec![masked, art, group], vec![(art, WRAP), (group, WRAP)]));
    }

    /// A group with text wrap options that has the name of the group a mask of several objects is kept
    /// in stays one group with its options when it is released from the mask.
    #[test]
    fn a_mask_that_is_a_group_named_opacity_mask_keeps_its_text_wrap() {
        let (mut s, t, _) = type_page();
        let masked = ellipse(&mut s);
        let members = [square(&mut s), square(&mut s)];
        let group = apply(&mut s, &members, "object.group", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        s.edit("Rename", |d, _| {
            d.node_mut(NodeId(group)).unwrap().name = Some("Opacity Mask".into());
            Ok(())
        })
        .unwrap();
        let around = lines(&s, t);

        apply(&mut s, &[masked, group], "transparency.makeOpacityMask", &json!({}));
        assert_eq!(above_type(&s), (vec![masked], vec![]));
        run(&mut s, "transparency.releaseOpacityMask", json!({"id": masked}));
        let (ids, wraps) = above_type(&s);
        let [_, art] = ids[..] else { panic!("the object and the group, got {ids:?}") };
        assert_eq!((ids, wraps, lines(&s, t)), (vec![masked, art], vec![(art, WRAP)], around));
        assert_eq!(s.doc().unwrap().doc.node(NodeId(art)).unwrap().children().map(Vec::len), Some(2));
    }

    /// Objects attached to a path keep their own text wrap options in the Objects on Path group, where
    /// type goes on wrapping around each. A path taken out of a Live Paint group has that group's.
    #[test]
    fn objects_attached_to_a_path_have_their_text_wrap() {
        let line = |s: &mut Session| run(s, "shape.line", json!({"x1": 50, "y1": 250, "x2": 350, "y2": 250}))["id"].as_u64().unwrap();

        let (mut s, t, plain) = type_page();
        let sources = [square(&mut s), ellipse(&mut s)];
        let path = line(&mut s);
        wrap_each(&mut s, &[(sources[0], Some(WRAP)), (sources[1], Some(OTHER))]);
        let before = (above_type(&s), lines(&s, t));
        let group = apply(&mut s, &sources, "object.objectsOnPath.attach", &json!({ "path": path })).unwrap();
        assert_eq!(above_type(&s), (vec![group], vec![(sources[0], WRAP), (sources[1], OTHER)]));
        let on_path = lines(&s, t);
        assert!(on_path != plain && on_path != before.1);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((above_type(&s), lines(&s, t)), before);

        let (mut s, _, _) = type_page();
        let sources = [ellipse(&mut s), square(&mut s)];
        wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
        let paint = apply(&mut s, &sources, "livePaint.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![paint], vec![(paint, WRAP)]));
        let path = line(&mut s);
        // Live Paint keeps its sources hidden, and `ids` takes no hidden object, so it is selected.
        let group = apply(&mut s, &[sources[1]], "object.objectsOnPath.attach", &json!({ "path": path })).unwrap();
        assert_eq!(above_type(&s), (vec![paint, group], vec![(paint, WRAP), (sources[1], WRAP)]));
    }

    /// Break Link gives the objects of a symbol the text wrap options of the instance, changed or not,
    /// when they share options, and else leaves them theirs.
    #[test]
    fn break_link_gives_the_objects_of_a_symbol_their_text_wrap_back() {
        let both = [Some(WRAP), Some(WRAP)];
        let one = [Some(WRAP), None];
        for (pair, changed, wraps) in [(both, None, vec![WRAP, WRAP]), (both, Some(OTHER), vec![OTHER, OTHER]), (one, Some(OTHER), vec![WRAP])] {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
            let instance = apply(&mut s, &sources, "symbol.new", &json!({})).unwrap();
            wrap_each(&mut s, &[(instance, changed)]);
            apply(&mut s, &[instance], "symbol.breakLink", &json!({}));
            let released: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
            assert_eq!(released, wraps, "{pair:?}, {changed:?}");
            assert_ne!(lines(&s, t), plain, "{pair:?}, {changed:?}");
        }
    }

    /// Break Link leaves objects that share text wrap options theirs when their outlines are together
    /// past the outline limit, as it does one object that large. Up to the limit they take the
    /// instance's.
    #[test]
    fn break_link_leaves_shared_text_wrap_past_the_outline_limit() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, Symbol, text::MAX_TAKEN_WRAP};

        // The square has 4 anchors and 1 subpath, and the zigzag 1 subpath.
        for (anchors, expected) in [(MAX_TAKEN_WRAP - 6, OTHER), (MAX_TAKEN_WRAP - 5, WRAP)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            s.edit("Add", |d, sel| {
                let mut members = vec![];
                for path in [shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), zigzag(anchors)] {
                    let mut n = Node::path(d.alloc_id(), path, Appearance::default_art());
                    n.extras_mut().wrap = Some(WRAP);
                    members.push(Arc::new(n));
                }
                let art = Node::group(d.alloc_id(), members);
                d.symbols.push(Symbol { name: "Pair".into(), dynamic: false, art: Arc::new(art) });
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
                instance.extras_mut().wrap = Some(OTHER);
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, instance)?]);
                Ok(())
            })
            .unwrap();
            run(&mut s, "symbol.breakLink", json!({}));
            let mut wraps = vec![];
            s.doc().unwrap().doc.layers[0].children().unwrap()[0].walk(&mut |n| wraps.extend(n.extras().wrap));
            assert_eq!(wraps, [expected, expected], "{anchors} anchors");
        }
    }

    /// Release Text Wrap on an envelope takes the options off the objects of a live object or compound
    /// path in it too, whether that one had options of its own or not.
    #[test]
    fn a_released_text_wrap_does_not_come_back_from_a_nested_live_object() {
        for (command, p) in
            [("object.blend.make", json!({"steps": 2})), ("object.compoundPath.make", json!({})), ("object.intertwine.make", json!({}))]
        {
            for inner_wrap in [Some(WRAP), None] {
                let name = format!("{command}, {inner_wrap:?}");
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &[(sources[0], Some(WRAP)), (sources[1], Some(OTHER))]);
                let inner = apply(&mut s, &sources, command, &p).unwrap();
                let made = apply(&mut s, &[inner], "object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap();
                wrap_each(&mut s, &[(made, Some(WRAP)), (inner, inner_wrap)]);
                let held: Vec<_> = [(made, Some(WRAP)), (inner, inner_wrap), (sources[0], Some(WRAP)), (sources[1], Some(OTHER))]
                    .into_iter()
                    .filter_map(|(id, wrap)| Some((id, wrap?)))
                    .collect();
                assert_eq!(above_type(&s).1, held, "{name}");
                run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{name}: text wrap released");
            }
        }
    }

    /// A piece copied out of an Intertwine group with Direct Selection has the group's text wrap
    /// options when the piece is within the outline limit, also when its path is past it. Pieces that
    /// are past it together, and a copy of that whole path, have none.
    #[test]
    fn a_small_piece_of_a_large_path_takes_the_text_wrap_of_the_group_it_leaves() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        let anchors = MAX_TAKEN_WRAP + 2;
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let large = s
            .edit("Add", |d, _| {
                let large = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                let id = large.id.0;
                let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(large), Arc::new(small)] });
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                d.insert(layer, 0, group)?;
                Ok(id)
            })
            .unwrap();
        run(&mut s, "select.anchors", json!({"id": large, "anchors": [[0, 0], [0, 1], [0, 2], [0, 3]], "mode": "set"}));
        run(&mut s, "edit.copy", json!({}));
        let copied = |s: &Session| s.clipboard.nodes.iter().map(|n| (n.path_data().unwrap().anchors().count(), n.extras().wrap)).collect::<Vec<_>>();
        assert_eq!(copied(&s), [(4, Some(WRAP))]);
        // All but two anchors: a piece from anchor 9,001 to 17,999, and one from 18,001 round to 8,999.
        let rest: Vec<[usize; 2]> = (0..anchors).filter(|a| ![9_000, 18_000].contains(a)).map(|a| [0, a]).collect();
        run(&mut s, "select.anchors", json!({"id": large, "anchors": rest, "mode": "set"}));
        run(&mut s, "edit.copy", json!({}));
        assert_eq!(copied(&s), [(8_999, None), (11_001, None)]);
        apply(&mut s, &[large], "edit.copy", &json!({}));
        assert_eq!(copied(&s), [(anchors, None)]);
    }

    /// Pieces copied out of a compound path with Direct Selection have its text wrap options when they
    /// are within the outline limit together. Pieces past it that are larger than the compound path have
    /// none: each has two ends, so pieces that meet at no anchor add up to more than their path.
    #[test]
    fn many_pieces_of_a_compound_path_past_the_outline_limit_have_no_text_wrap() {
        use vectorcraft_doc::{Appearance, Node};

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        ellipse(&mut s);
        let small = ellipse(&mut s);
        let large = s
            .edit("Add", |d, _| {
                let n = Node::path(d.alloc_id(), zigzag(18_000), Appearance::default_art());
                let layer = d.default_layer();
                Ok(d.insert(layer, 2, n)?)
            })
            .unwrap()
            .0;
        wrap_each(&mut s, &[(small, Some(WRAP)), (large, Some(WRAP))]);
        let compound = apply(&mut s, &[small, large], "object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(above_type(&s).1, [(compound, WRAP)]);
        // Two segments of every three make pieces of three anchors: 24,000 anchors and subpaths of
        // 6,000 pieces, where the compound path has 18,006.
        for (segments, pieces, wrap) in [(6, 2, Some(WRAP)), (18_000, 6_000, None)] {
            let picked: Vec<[usize; 2]> = (0..segments).filter(|i| i % 3 != 2).map(|i| [0, i]).collect();
            run(&mut s, "select.segments", json!({"id": large, "segments": picked, "mode": "set"}));
            run(&mut s, "edit.copy", json!({}));
            let copied: Vec<_> = s.clipboard.nodes.iter().map(|n| (n.path_data().unwrap().anchors().count(), n.extras().wrap)).collect();
            assert_eq!(copied, vec![(3, wrap); pieces]);
        }
    }

    /// Release Text Wrap on a live object or compound path takes the options off the objects in it
    /// too, so Release does not bring them back.
    #[test]
    fn a_released_text_wrap_does_not_come_back_with_the_objects() {
        for (command, p, release) in live_commands_of_two() {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[0], Some(WRAP)), (sources[1], Some(OTHER))]);
            apply(&mut s, &sources, command, &p);
            let made = above_type(&s).0[0];
            wrap_each(&mut s, &[(made, Some(WRAP))]);
            assert_eq!(above_type(&s).1, [(made, WRAP), (sources[0], WRAP), (sources[1], OTHER)], "{command}");
            run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain.clone()), "{command}: text wrap released");
            apply(&mut s, &[made], release, &json!({}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{command}: released");
        }
    }

    /// A path moved out of a compound path, an Intertwine group or a Live Paint group in the Layers
    /// panel has the text wrap options it gave that object, and so has a copy of its row and a pasted
    /// copy. An Intertwine group left with one member gives them to that member.
    #[test]
    fn an_object_taken_out_of_a_live_object_has_its_text_wrap() {
        for (command, alone) in [("object.compoundPath.make", false), ("object.intertwine.make", true), ("livePaint.make", false)] {
            for copy in [false, true] {
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
                apply(&mut s, &sources, command, &json!({}));
                let made = above_type(&s).0[0];
                assert_eq!(above_type(&s).1, [(made, WRAP)], "{command}");
                let row = json!({"ids": [sources[1]], "target": made, "place": "above", "copy": copy});
                let out = run(&mut s, "layer.move", row)["ids"][0].as_u64().unwrap();
                let rest = if alone && !copy { sources[0] } else { made };
                assert_eq!(above_type(&s), (vec![rest, out], vec![(rest, WRAP), (out, WRAP)]), "{command}, copy {copy}");
                assert_ne!(lines(&s, t), plain, "{command}, copy {copy}");
            }
        }

        let (mut s, _, _) = type_page();
        let sources = [ellipse(&mut s), square(&mut s)];
        wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
        apply(&mut s, &sources, "object.compoundPath.make", &json!({}));
        let made = above_type(&s).0[0];
        apply(&mut s, &sources[..1], "edit.copy", &json!({}));
        run(&mut s, "edit.paste", json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (2, ids.iter().map(|id| (*id, WRAP)).collect()));
        assert_eq!(ids[0], made);
    }

    /// An Intertwine group left with one member gives that member its text wrap options. When the member
    /// is past the outline limit or hidden, which takes none, the group stays around it as a plain group
    /// with the options. Text goes on wrapping around the member, a hidden one from when it is shown.
    #[test]
    fn an_intertwine_group_keeps_a_text_wrap_that_its_last_member_does_not_take() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        let params = crate::cmd::find_command("layer.move").unwrap().params;
        assert!(params.contains("a text wrap that the member cannot take because it is hidden"), "{params}");

        for (anchors, visible, takes) in [(100, true, true), (MAX_TAKEN_WRAP, true, false), (100, false, false)] {
            for command in ["layer.move", "layer.merge", "layer.collectInNew", "node.move"] {
                let name = format!("{command}, {anchors} anchors, shown {visible}");
                let (mut s, t, plain) = type_page();
                let (group, member, out) = s
                    .edit("Add", |d, _| {
                        // The square is in the frame of the type and the zigzag is below it.
                        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0)), Appearance::default_art());
                        let mut below = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                        below.transform(Affine::translate((0.0, 500.0)), false);
                        let mut member = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(below)]);
                        member.visible = visible;
                        // The object that leaves is below the frame too, so only the member moves type.
                        let out = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                        let (member_id, out_id) = (member.id.0, out.id.0);
                        let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member), Arc::new(out)] });
                        group.extras_mut().wrap = Some(WRAP);
                        let layer = d.default_layer();
                        Ok((d.insert(layer, 1, group)?.0, member_id, out_id))
                    })
                    .unwrap();
                let steps = s.doc().unwrap().history.undo.len();
                let layer = s.doc().unwrap().doc.layers[0].id.0;
                let params = match command {
                    "layer.move" => json!({"ids": [out], "target": group, "place": "above"}),
                    "layer.merge" => json!({"ids": [out, layer]}),
                    "layer.collectInNew" => json!({"ids": [out]}),
                    _ => json!({"id": out, "parent": layer}),
                };
                run(&mut s, command, params);
                assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{name}: one undo step");
                let d = &s.doc().unwrap().doc;
                assert_eq!(d.node(NodeId(group)).is_none(), takes, "{name}: the group is gone");
                assert_eq!((wrap_of(&s, member), wrap_of(&s, out)), (takes.then_some(WRAP), Some(WRAP)), "{name}");
                if !takes {
                    let left = d.node(NodeId(group)).unwrap();
                    assert!(matches!(left.kind, NodeKind::Group { clip: false, .. }), "{name}: a plain group");
                    assert_eq!((left.extras().wrap, d.parent_of(NodeId(member))), (Some(WRAP), Some(NodeId(group))), "{name}");
                }
                if visible {
                    assert_ne!(lines(&s, t), plain, "{name}");
                } else {
                    assert_eq!(lines(&s, t), plain, "{name}");
                    run(&mut s, "object.setProps", json!({"ids": [member], "visible": true}));
                    assert_ne!(lines(&s, t), plain, "{name}: shown again");
                }
                run(&mut s, "edit.undo", json!({}));
                if !visible {
                    run(&mut s, "edit.undo", json!({}));
                }
                let d = &s.doc().unwrap().doc;
                assert!(matches!(d.node(NodeId(group)).unwrap().kind, NodeKind::Intertwine { .. }), "{name}: undone");
                assert_eq!([group, member, out].map(|id| wrap_of(&s, id)), [Some(WRAP), None, None], "{name}: undone");
            }
        }
    }

    /// An Intertwine group left with one member past the outline limit loses its text wrap options when
    /// the member's outline is too much work for all the area type below, so the move is not refused.
    #[test]
    fn an_intertwine_group_drops_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK};
        use vectorcraft_doc::{Appearance, Node};

        for opacity in [1.0, 0.5] {
            let (mut s, t, _) = type_page();
            let (group, member, out) = s
                .edit("Add", |d, _| {
                    let layer = d.default_layer();
                    let text = d.node(NodeId(t)).unwrap().clone();
                    for _ in 0..MAX_WRAP_WORK / MAX_TAKEN_WRAP {
                        let copy = d.reid(&text);
                        d.insert(layer, 1, copy)?;
                    }
                    let member = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                    let out = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                    let (member_id, out_id) = (member.id.0, out.id.0);
                    let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member), Arc::new(out)] });
                    group.extras_mut().wrap = Some(WRAP);
                    group.opacity = opacity;
                    Ok((d.insert(layer, usize::MAX, group)?.0, member_id, out_id))
                })
                .unwrap();
            let reply = run(&mut s, "layer.move", json!({"ids": [out], "target": group, "place": "above"}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
            assert_eq!((wrap_of(&s, member), wrap_of(&s, out)), (None, Some(WRAP)), "opacity {opacity}");
            let left = s.doc().unwrap().doc.node(NodeId(group)).map(|n| n.extras().wrap);
            assert_eq!(left, (opacity < 1.0).then_some(None), "opacity {opacity}: a group with an opacity stays");
        }
    }

    /// An Intertwine group counts as its frame for the type below, and the objects that are outside it after
    /// the move count by their outlines. When the outline of its last member or of the object that left is
    /// too much work for all the area type below, that object has no text wrap after the move, whether the
    /// options were its own or the group's. The small object keeps the options it takes.
    #[test]
    fn an_object_from_an_intertwine_group_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK};
        use vectorcraft_doc::{Appearance, Node};

        // An outline small enough to take the options of the group.
        let anchors = MAX_TAKEN_WRAP - 1000;
        let cases = [
            ("the last member takes the group's", false, Some(WRAP), None, 1.0),
            ("the last member has its own", false, None, Some(OTHER), 1.0),
            ("the last member of a group that stays has its own", false, None, Some(OTHER), 0.5),
            ("the moved object takes the group's", true, Some(WRAP), None, 1.0),
        ];
        for (name, large_leaves, of_group, own, opacity) in cases {
            let (mut s, t, _) = type_page();
            let (group, large, small) = s
                .edit("Add", |d, _| {
                    let layer = d.default_layer();
                    let text = d.node(NodeId(t)).unwrap().clone();
                    for _ in 0..=MAX_WRAP_WORK / anchors {
                        let copy = d.reid(&text);
                        d.insert(layer, 1, copy)?;
                    }
                    let mut large = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    large.extras_mut().wrap = own;
                    let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                    let (large_id, small_id) = (large.id.0, small.id.0);
                    let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(large), Arc::new(small)] });
                    group.extras_mut().wrap = of_group;
                    group.opacity = opacity;
                    Ok((d.insert(layer, usize::MAX, group)?.0, large_id, small_id))
                })
                .unwrap();
            let steps = s.doc().unwrap().history.undo.len();
            let out = if large_leaves { large } else { small };
            let reply = run(&mut s, "layer.move", json!({"ids": [out], "target": group, "place": "above"}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
            assert_eq!((wrap_of(&s, large), wrap_of(&s, small)), (None, of_group), "{name}");
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.node(NodeId(group)).is_some(), opacity < 1.0, "{name}: a group with an opacity stays");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{name}: one undo step");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!([group, large, small].map(|id| wrap_of(&s, id)), [of_group, own, None], "{name}: undone");
        }
    }

    #[test]
    fn a_small_wrap_inside_an_intertwine_member_survives_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (group, member, large, small, out) = s
            .edit("Add", |d, _| {
                let layer = d.default_layer();
                let text = d.node(NodeId(t)).unwrap().clone();
                for _ in 0..MAX_WRAP_WORK / MAX_TAKEN_WRAP {
                    let copy = d.reid(&text);
                    d.insert(layer, 1, copy)?;
                }
                let mut large = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                let mut small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0)), Appearance::default_art());
                large.extras_mut().wrap = Some(WRAP);
                small.extras_mut().wrap = Some(OTHER);
                let (large_id, small_id) = (large.id.0, small.id.0);
                let mut member = Node::group(d.alloc_id(), vec![Arc::new(large), Arc::new(small)]);
                member.extras_mut().wrap = Some(WRAP);
                let out = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                let (member_id, out_id) = (member.id.0, out.id.0);
                let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member), Arc::new(out)] });
                group.extras_mut().wrap = Some(WRAP);
                Ok((d.insert(layer, usize::MAX, group)?.0, member_id, large_id, small_id, out_id))
            })
            .unwrap();

        let reply = run(&mut s, "layer.move", json!({"ids": [out], "target": group, "place": "above"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert!(s.doc().unwrap().doc.node(NodeId(group)).is_none());
        assert_eq!([member, large, small].map(|id| wrap_of(&s, id)), [None, None, Some(OTHER)]);
        assert_eq!(wrap_of(&s, out), Some(WRAP), "the small object that left keeps the options it takes along");
    }

    /// A cross-layer move refreshes both layers within one budget. Only the largest outline
    /// above area type gives up its wrap.
    #[test]
    fn moving_members_between_layers_drops_only_the_largest_wrap() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let source = s.doc().unwrap().doc.layers[0].id;
        let destination = run(&mut s, "layer.new", json!({"top": true}))["id"].as_u64().unwrap();
        let target = NodeId(destination);
        let (groups, members, moved) = s
            .edit("Add", |d, _| {
                let text = d.node(NodeId(t)).unwrap().clone();
                for _ in 0..MAX_WRAP_WORK / (4 * MAX_TAKEN_WRAP) + 1 {
                    let copy = d.reid(&text);
                    d.insert(Some(target), usize::MAX, copy)?;
                    let copy = d.reid(&text);
                    d.insert(Some(source), usize::MAX, copy)?;
                }
                let mut wrap = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                wrap.extras_mut().wrap = Some(OTHER);
                d.insert(Some(target), usize::MAX, wrap)?;

                let (mut groups, mut members, mut moved) = ([0; 5], [0; 5], [0; 5]);
                let cases = [
                    (MAX_TAKEN_WRAP, true, true, usize::MAX),
                    (100, false, true, usize::MAX),
                    (2 * MAX_TAKEN_WRAP, true, true, usize::MAX),
                    (3 * MAX_TAKEN_WRAP, true, false, usize::MAX),
                    (4 * MAX_TAKEN_WRAP, true, true, 0),
                ];
                for (i, (anchors, member_visible, group_visible, index)) in cases.into_iter().enumerate() {
                    let mut member = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    member.visible = member_visible;
                    let out = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                    (members[i], moved[i]) = (member.id.0, out.id.0);
                    let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member), Arc::new(out)] });
                    group.visible = group_visible;
                    group.extras_mut().wrap = Some(WRAP);
                    groups[i] = d.insert(Some(source), index, group)?.0;
                }
                Ok((groups, members, moved))
            })
            .unwrap();

        run(&mut s, "layer.move", json!({"ids": moved, "target": destination, "place": "inside"}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(moved.map(|id| d.parent_of(NodeId(id))), [Some(target); 5]);
        for i in [0, 1, 3, 4] {
            let group = d.node(NodeId(groups[i])).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }));
            assert_eq!(d.parent_of(NodeId(members[i])), Some(group.id));
            assert_eq!(group.extras().wrap, Some(WRAP));
        }
        assert!(!d.node(NodeId(groups[3])).unwrap().visible);
        assert!(d.node(NodeId(groups[2])).is_none());
        assert_eq!(d.parent_of(NodeId(members[2])), Some(source));
        assert_eq!(wrap_of(&s, members[2]), None);
    }

    /// The anchors of an outline small enough to take the options of a live object.
    const COSTLY: usize = vectorcraft_doc::text::MAX_TAKEN_WRAP - 1000;

    /// Adds so many copies of area type `t` below everything else that wrapping them all around one
    /// outline of [`COSTLY`] anchors is over the work limit.
    fn crowd(s: &mut Session, t: u64) {
        s.edit("Add Type", |d, _| {
            let layer = d.default_layer();
            let text = d.node(NodeId(t)).unwrap().clone();
            for _ in 0..=vectorcraft_doc::text::MAX_WRAP_WORK / COSTLY {
                let copy = d.reid(&text);
                d.insert(layer, 1, copy)?;
            }
            Ok(())
        })
        .unwrap();
    }

    /// Three squares and, on top, a path of [`COSTLY`] anchors, with the options `wraps`.
    fn costly_sources(d: &mut vectorcraft_doc::Document, wraps: [Option<vectorcraft_doc::TextWrap>; 4]) -> [vectorcraft_doc::Node; 4] {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        [0, 1, 2, 3].map(|i| {
            let x = 40.0 * i as f64;
            let path = if i == 3 { zigzag(COSTLY) } else { shapes::rectangle(Rect::new(x, 450.0, x + 10.0, 460.0)) };
            let mut n = Node::path(d.alloc_id(), path, Appearance::default_art());
            n.extras_mut().wrap = wraps[i];
            n
        })
    }

    /// A blend of `keys` with `steps` steps between two of them.
    fn blend_of(d: &mut vectorcraft_doc::Document, keys: Vec<vectorcraft_doc::Node>, steps: u32) -> vectorcraft_doc::Node {
        use vectorcraft_doc::{BlendSpacing, BlendSpec, Node};

        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() });
        Node::new(d.alloc_id(), NodeKind::Blend { children: keys.into_iter().map(std::sync::Arc::new).collect(), spec })
    }

    /// A blend counts as its frame for the type below, and an object that is outside it after the move
    /// by its own outline. When that is too much work for all the area type below, the object loses the
    /// options it takes along, a small one keeps them, and the move goes ahead with a warning.
    #[test]
    fn an_object_that_leaves_a_blend_loses_a_text_wrap_past_the_work_limit() {
        for (command, copy) in [
            ("layer.move", false),
            ("layer.move", true),
            ("node.move", false),
            ("layer.collectInNew", false),
            ("layer.merge", false),
            ("object.arrange.sendToCurrentLayer", false),
            ("object.group", false),
            ("object.clippingMask.make", false),
        ] {
            let name = format!("{command}, copy {copy}");
            let (mut s, t, _) = type_page();
            let (blend, small, large) = s
                .edit("Add", |d, _| {
                    let keys = costly_sources(d, [None; 4]);
                    let (small, large) = (keys[0].id.0, keys[3].id.0);
                    let mut blend = blend_of(d, keys.into(), 1);
                    blend.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok((d.insert(layer, usize::MAX, blend)?.0, small, large))
                })
                .unwrap();
            let outside = square(&mut s);
            crowd(&mut s, t);
            let layer = s.doc().unwrap().doc.layers[0].id.0;
            let steps = s.doc().unwrap().history.undo.len();
            // The other object and whether it is one that leaves the blend too.
            let (other, leaves) = match command {
                "object.group" | "object.clippingMask.make" => (Some(outside), false),
                "node.move" => (None, false),
                _ => (Some(small), true),
            };
            let ids: Vec<u64> = other.into_iter().chain([large]).collect();
            let p = match command {
                "layer.move" => json!({"ids": ids, "target": blend, "place": "above", "copy": copy}),
                "node.move" => json!({"id": large, "parent": layer}),
                "layer.collectInNew" => json!({ "ids": ids }),
                "layer.merge" => json!({"ids": [small, large, layer]}),
                _ => json!({}),
            };
            run(&mut s, "select.set", json!({ "ids": ids }));
            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{name}: {reply}");
            let placed = |i: usize, id: u64| if copy { reply["ids"][i].as_u64().unwrap() } else { id };
            let moved = placed(1, large);
            assert!(!s.doc().unwrap().doc.ancestry(NodeId(moved)).unwrap().contains(&NodeId(blend)), "{name}");
            assert_eq!([blend, moved].map(|id| wrap_of(&s, id)), [Some(WRAP), None], "{name}");
            if leaves {
                assert_eq!(wrap_of(&s, placed(0, small)), Some(WRAP), "{name}: the small object");
            }
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{name}: one undo step");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!([blend, small, large].map(|id| wrap_of(&s, id)), [Some(WRAP), None, None], "{name}: undone");
        }
    }

    /// Match Objects takes a group out of an Intertwine group, and Release to Layers takes out what the
    /// group holds. What leaves loses the options it takes along when its outline is too much work for all
    /// the area type below.
    #[test]
    fn match_objects_and_release_to_layers_drop_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use vectorcraft_doc::Node;

        for command in ["addon.arrange.match", "layer.releaseToLayers"] {
            let (mut s, t, _) = type_page();
            let (live, group, large) = s
                .edit("Add", |d, _| {
                    let [a, b, _, large] = costly_sources(d, [None; 4]);
                    let large_id = large.id.0;
                    let group = Node::group(d.alloc_id(), vec![Arc::new(large)]);
                    let group_id = group.id.0;
                    let mut live = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(a), Arc::new(b), Arc::new(group)] });
                    live.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok((d.insert(layer, usize::MAX, live)?.0, group_id, large_id))
                })
                .unwrap();
            let outside = square(&mut s);
            crowd(&mut s, t);
            let (moved, p) = if command == "addon.arrange.match" {
                run(&mut s, "select.set", json!({"ids": [group, outside]}));
                (group, json!({"source": "top", "stacking": true}))
            } else {
                (large, json!({ "id": group }))
            };
            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            assert!(!s.doc().unwrap().doc.ancestry(NodeId(moved)).unwrap().contains(&NodeId(live)), "{command}");
            assert_eq!([live, moved].map(|id| wrap_of(&s, id)), [Some(WRAP), None], "{command}");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().doc.ancestry(NodeId(large)).unwrap().contains(&NodeId(live)), "{command}: undone");
        }
    }

    /// Make Compound Path with a key of a blend, or a group that is one, counts the outline of the key. The
    /// compound path has no text wrap when that is too much work for all the area type below.
    #[test]
    fn a_compound_path_of_a_blend_key_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use vectorcraft_doc::Node;

        for grouped in [false, true] {
            let (mut s, t, _) = type_page();
            let (blend, key) = s
                .edit("Add", |d, _| {
                    let [a, b, _, large] = costly_sources(d, [None; 4]);
                    let key = if grouped { Node::group(d.alloc_id(), vec![Arc::new(large)]) } else { large };
                    let key_id = key.id.0;
                    let mut blend = blend_of(d, vec![a, b, key], 1);
                    blend.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok((d.insert(layer, usize::MAX, blend)?.0, key_id))
                })
                .unwrap();
            let outside = square(&mut s);
            wrap_each(&mut s, &[(outside, Some(WRAP))]);
            crowd(&mut s, t);
            run(&mut s, "select.set", json!({"ids": [key, outside]}));
            let reply = run(&mut s, "object.compoundPath.make", json!({}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "grouped {grouped}: {reply}");
            let made = reply["id"].as_u64().unwrap();
            assert_eq!([blend, made].map(|id| wrap_of(&s, id)), [Some(WRAP), None], "grouped {grouped}");
            assert!(!s.doc().unwrap().doc.node(NodeId(made)).unwrap().holds_text_wrap(), "grouped {grouped}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!([blend, outside].map(|id| wrap_of(&s, id)), [Some(WRAP); 2], "grouped {grouped}: undone");
        }
    }

    /// Type wraps around the faces and edges of a Live Paint group, and after Release around its paths. The
    /// largest path has no text wrap when that is too much work for all the area type below, whether the
    /// options were the group's or its own.
    #[test]
    fn a_released_live_paint_path_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::live_paint::{FACE_NAME, LIVE_PAINT_NAME, SOURCES_NAME};
        use vectorcraft_doc::{Appearance, Node};

        for (of_group, own) in [(Some(WRAP), None), (None, Some(OTHER))] {
            let (mut s, t, _) = type_page();
            let (group, small, large) = s
                .edit("Add", |d, _| {
                    let [small, _, _, large] = costly_sources(d, [own; 4]);
                    let (small_id, large_id) = (small.id.0, large.id.0);
                    let mut sources = Node::group(d.alloc_id(), vec![Arc::new(small), Arc::new(large)]);
                    sources.name = Some(SOURCES_NAME.into());
                    sources.visible = false;
                    let mut face = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 450.0, 10.0, 460.0)), Appearance::default_art());
                    face.name = Some(FACE_NAME.into());
                    let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
                    group.name = Some(LIVE_PAINT_NAME.into());
                    group.extras_mut().wrap = of_group;
                    let layer = d.default_layer();
                    Ok((d.insert(layer, usize::MAX, group)?.0, small_id, large_id))
                })
                .unwrap();
            crowd(&mut s, t);
            let reply = run(&mut s, "livePaint.release", json!({"ids": [group]}));
            assert_eq!(reply["ids"], json!([small, large]));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
            assert_eq!([small, large].map(|id| wrap_of(&s, id)), [of_group.or(own), None]);
            run(&mut s, "edit.undo", json!({}));
            assert_eq!([group, small, large].map(|id| wrap_of(&s, id)), [of_group, own, own], "undone");
        }
    }

    /// Release gives the options of a live object to the objects it gives back, or leaves those they
    /// have. The one whose outline is too much work for all the area type below loses them, and the
    /// release goes ahead with a warning.
    #[test]
    fn release_drops_a_text_wrap_past_the_work_limit() {
        let differing = [Some(WRAP), Some(OTHER), Some(OTHER), Some(OTHER)];
        for (make, release, wraps) in [
            ("object.blend.make", "object.blend.release", [Some(WRAP); 4]),
            ("object.intertwine.make", "object.intertwine.release", [Some(WRAP); 4]),
            ("object.repeat.mirror", "object.repeat.release", [Some(WRAP); 4]),
            ("object.envelope.makeWithWarp", "object.envelope.release", [Some(WRAP); 4]),
            ("object.compoundPath.make", "object.compoundPath.release", differing),
        ] {
            let (mut s, t, _) = type_page();
            let direct = make == "object.blend.make";
            let (made, ids) = s
                .edit("Add", |d, _| {
                    let sources = costly_sources(d, if direct { [None; 4] } else { wraps });
                    let ids = sources.each_ref().map(|n| n.id.0);
                    let layer = d.default_layer();
                    let mut made = None;
                    if direct {
                        let mut blend = blend_of(d, sources.into(), 1);
                        blend.extras_mut().wrap = Some(WRAP);
                        made = Some(d.insert(layer, usize::MAX, blend)?.0);
                    } else {
                        for n in sources {
                            d.insert(layer, usize::MAX, n)?;
                        }
                    }
                    Ok((made, ids))
                })
                .unwrap();
            let made = made.unwrap_or_else(|| {
                apply(&mut s, &ids, make, &json!({}));
                above_type(&s).0[0]
            });
            crowd(&mut s, t);
            let before = [made, ids[0], ids[1], ids[2], ids[3]].map(|id| wrap_of(&s, id));
            run(&mut s, "select.set", json!({"ids": [made]}));
            let reply = run(&mut s, release, json!({}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{release}: {reply}");
            assert_eq!(ids.map(|id| wrap_of(&s, id)), [wraps[0], wraps[1], wraps[2], None], "{release}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!([made, ids[0], ids[1], ids[2], ids[3]].map(|id| wrap_of(&s, id)), before, "{release}: undone");
        }
    }

    /// The outline of a group with a text wrap counts the keys of a blend in it once the blend is
    /// released. The group loses its options when that is too much work, and then the large key does.
    #[test]
    fn a_group_around_a_released_blend_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use vectorcraft_doc::Node;

        let (mut s, t, _) = type_page();
        let (group, blend, keys) = s
            .edit("Add", |d, _| {
                let sources = costly_sources(d, [Some(OTHER); 4]);
                let keys = sources.each_ref().map(|n| n.id.0);
                let blend = blend_of(d, sources.into(), 1);
                let blend_id = blend.id.0;
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                Ok((d.insert(layer, usize::MAX, group)?.0, blend_id, keys))
            })
            .unwrap();
        crowd(&mut s, t);
        run(&mut s, "select.set", json!({"ids": [blend]}));
        let reply = run(&mut s, "object.blend.release", json!({}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(wrap_of(&s, group), None);
        assert_eq!(keys.map(|id| wrap_of(&s, id)), [Some(OTHER), Some(OTHER), Some(OTHER), None]);
    }

    /// An Intertwine group with an opacity becomes a plain group when one member is left. A group with a
    /// text wrap around it then counts that member's outline, and loses its options when that is too much
    /// work for all the area type below.
    #[test]
    fn a_group_around_a_one_member_intertwine_group_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use vectorcraft_doc::Node;

        let (mut s, t, _) = type_page();
        let (outer, inner, small) = s
            .edit("Add", |d, _| {
                let [small, _, _, large] = costly_sources(d, [None; 4]);
                let small_id = small.id.0;
                let mut inner = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(large), Arc::new(small)] });
                inner.opacity = 0.5;
                let inner_id = inner.id.0;
                let mut outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
                outer.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                Ok((d.insert(layer, usize::MAX, outer)?.0, inner_id, small_id))
            })
            .unwrap();
        crowd(&mut s, t);
        let reply = run(&mut s, "layer.move", json!({"ids": [small], "target": outer, "place": "above"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert!(matches!(s.doc().unwrap().doc.node(NodeId(inner)).unwrap().kind, NodeKind::Group { clip: false, .. }));
        assert_eq!(wrap_of(&s, outer), None);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, outer), Some(WRAP));
    }

    /// Remove from Shaper Group of the last shape removes the group too. The shape keeps the group's text
    /// wrap when it fits without the group's drawn outline, here in a document that is over the work limit.
    #[test]
    fn the_last_shape_of_a_shaper_group_keeps_a_text_wrap_that_fits_without_the_group() {
        use std::sync::Arc;

        use vectorcraft_doc::{Appearance, Node, shaper};

        let (mut s, t, _) = type_page();
        crowd(&mut s, t);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let [shape, drawn] = [500, 0].map(|more| Node::path(d.alloc_id(), zigzag(COSTLY / 2 + more), Appearance::default_art()));
        let source = shape.id.0;
        let mut sources = Node::group(d.alloc_id(), vec![Arc::new(shape)]);
        sources.name = Some(shaper::SOURCES.into());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(drawn)]);
        group.extras_mut().shaper = Some(Box::default());
        group.extras_mut().wrap = Some(WRAP);
        let layer = d.default_layer();
        let group = d.insert(layer, usize::MAX, group).unwrap();
        let reply = run(&mut s, "shaper.releaseSource", json!({"source": source}));
        assert_eq!(reply, json!({"id": source}));
        assert!(s.doc().unwrap().doc.node(group).is_none());
        assert_eq!(wrap_of(&s, source), Some(WRAP));
    }

    /// Release All Containers takes the options only off the objects of the containers it takes apart: a
    /// locked path with a larger outline, which it leaves whole, keeps its text wrap.
    #[test]
    fn release_all_containers_keeps_the_text_wrap_of_other_objects() {
        use std::sync::Arc;

        use craft_geom::FillRule;
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (locked, paths) = s
            .edit("Add", |d, _| {
                let mut path = |anchors: usize, wrap| {
                    let mut n = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    n.extras_mut().wrap = Some(wrap);
                    n
                };
                let mut locked = path(COSTLY / 2 + 500, WRAP);
                locked.locked = true;
                // Compound paths without options of their own hide those of their paths.
                let children = [path(COSTLY / 2 - 500, OTHER), path(100, OTHER)];
                let paths = children.each_ref().map(|n| n.id.0);
                let compound = Node::new(d.alloc_id(), NodeKind::Compound { children: children.map(Arc::new).into(), rule: FillRule::NonZero });
                let layer = d.default_layer();
                let locked = d.insert(layer, usize::MAX, locked)?.0;
                d.insert(layer, usize::MAX, compound)?;
                Ok((locked, paths))
            })
            .unwrap();
        crowd(&mut s, t);
        let reply = run(&mut s, "addon.cleanup.releaseAll", json!({"scope": "document"}));
        assert_eq!(reply["compoundPaths"], 1, "{reply}");
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!([locked, paths[0], paths[1]].map(|id| wrap_of(&s, id)), [Some(WRAP), None, Some(OTHER)]);
    }

    /// Release All Containers keeps a path's active wrap when releasing its group leaves the
    /// options and outline unchanged.
    #[test]
    fn release_all_containers_keeps_a_wrap_already_active_in_a_group() {
        use std::sync::Arc;

        use craft_geom::FillRule;
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (grouped, paths) = s
            .edit("Add", |d, _| {
                let mut path = |anchors, wrap| {
                    let mut n = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    n.extras_mut().wrap = Some(wrap);
                    n
                };
                let grouped = path(COSTLY / 2 + 500, WRAP);
                let grouped_id = grouped.id.0;
                let children = [path(COSTLY / 2 - 500, OTHER), path(100, OTHER)];
                let paths = children.each_ref().map(|n| n.id.0);
                let group = Node::group(d.alloc_id(), vec![Arc::new(grouped)]);
                let compound = Node::new(d.alloc_id(), NodeKind::Compound { children: children.map(Arc::new).into(), rule: FillRule::NonZero });
                let layer = d.default_layer();
                d.insert(layer, usize::MAX, group)?;
                d.insert(layer, usize::MAX, compound)?;
                Ok((grouped_id, paths))
            })
            .unwrap();
        crowd(&mut s, t);

        let reply = run(&mut s, "addon.cleanup.releaseAll", json!({"scope": "document"}));
        assert_eq!(reply["groups"], 1, "{reply}");
        assert_eq!(reply["compoundPaths"], 1, "{reply}");
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!([grouped, paths[0], paths[1]].map(|id| wrap_of(&s, id)), [Some(WRAP), None, Some(OTHER)]);
    }

    /// Moving the last source out of a Live Paint group removes its drawn edge. The source keeps
    /// the group's text wrap when its outline fits on its own.
    #[test]
    fn the_last_live_paint_source_keeps_a_text_wrap_that_fits_after_rebuilding() {
        use std::sync::Arc;

        use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
        use vectorcraft_doc::color::Paint;
        use vectorcraft_doc::live_paint::{EDGE_NAME, LIVE_PAINT_NAME, SOURCES_NAME};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (group, source, edge) = s
            .edit("Add", |d, _| {
                let source = Node::path(d.alloc_id(), zigzag(COSTLY / 2 + 500), Appearance::default_art());
                let source_id = source.id.0;
                let mut sources = Node::group(d.alloc_id(), vec![Arc::new(source)]);
                sources.name = Some(SOURCES_NAME.into());
                sources.visible = false;
                let stroke = Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0))], ..Default::default() };
                let mut edge = Node::path(d.alloc_id(), zigzag(COSTLY / 2), stroke);
                let edge_id = edge.id;
                edge.name = Some(EDGE_NAME.into());
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(edge)]);
                group.name = Some(LIVE_PAINT_NAME.into());
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                Ok((d.insert(layer, usize::MAX, group)?.0, source_id, edge_id))
            })
            .unwrap();
        crowd(&mut s, t);

        let reply = run(&mut s, "layer.move", json!({"ids": [source], "target": group, "place": "above"}));
        assert_eq!(reply, json!({"ids": [source]}));
        let d = &s.doc().unwrap().doc;
        assert!(d.node(edge).is_none());
        assert_eq!(d.parent_of(NodeId(source)), d.parent_of(NodeId(group)));
        assert_eq!(wrap_of(&s, source), Some(WRAP));
    }

    /// A document with `frames` copies of a one-word area text frame at the bottom of the layer.
    fn short_area_type_page(frames: usize) -> (Session, u64) {
        use std::sync::Arc;

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let text = run(&mut s, "text.create", json!({"x": 0, "y": 520, "text": "word", "size": 12, "area": {"width": 60, "height": 25}}));
        let id = text["id"].as_u64().unwrap();
        s.edit("Add Type", |d, _| {
            let text = d.node(NodeId(id)).unwrap().clone();
            let copies: Vec<_> = (1..frames).map(|_| Arc::new(d.reid(&text))).collect();
            d.children_mut(d.default_layer())?.extend(copies);
            Ok(())
        })
        .unwrap();
        (s, id)
    }

    /// The corners of a [`round_path`].
    const CORNERS: usize = 500;

    /// A closed path of [`CORNERS`] corners, 100 pt from (300, 330).
    fn round_path(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
        use craft_geom::{PathData, Point, SubPath};

        let points: Vec<_> = (0..CORNERS)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / CORNERS as f64;
                Point::new(300.0 + 100.0 * angle.cos(), 330.0 + 100.0 * angle.sin())
            })
            .collect();
        let path = PathData::single(SubPath::polyline(&points, true));
        vectorcraft_doc::Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art())
    }

    /// Adds a blend with the options `wrap` whose middle key is a [`round_path`], and gives that key.
    fn add_round_key(s: &mut Session, wrap: Option<vectorcraft_doc::TextWrap>) -> u64 {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        s.edit("Add Blend", |d, _| {
            let middle = round_path(d);
            let key = middle.id.0;
            let [a, b] =
                [100.0, 450.0].map(|x| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 320.0, x + 10.0, 330.0)), Appearance::default_art()));
            let mut blend = blend_of(d, vec![a, middle, b], 1);
            blend.extras_mut().wrap = wrap;
            d.insert(d.default_layer(), usize::MAX, blend)?;
            Ok(key)
        })
        .unwrap()
    }

    /// Whether the document is over the work limit with the options `WRAP` on object `id`.
    fn too_large_to_wrap(s: &Session, id: u64) -> bool {
        use vectorcraft_doc::text::{MAX_WRAP_WORK, wrap_work};

        let mut trial = (*s.doc().unwrap().doc).clone();
        trial.node_mut(NodeId(id)).unwrap().extras_mut().wrap = Some(WRAP);
        wrap_work(&trial) > MAX_WRAP_WORK
    }

    /// Make and Merge Live Paint, and the Live Paint Bucket on paths that are not live yet, take a key
    /// out of a blend that counts as its frame. When the faces and edges of the group are too much work
    /// for the type below, the group has no text wrap and the reply warns about it.
    #[test]
    fn live_paint_made_of_a_large_blend_key_loses_a_text_wrap_past_the_work_limit() {
        for command in ["livePaint.make", "livePaint.merge", "livePaint.fill"] {
            let (mut s, _) = short_area_type_page(5 * vectorcraft_doc::text::MAX_WRAP_WORK / (4 * CORNERS));
            let key = add_round_key(&mut s, Some(WRAP));
            let mut other = square(&mut s);
            if command == "livePaint.merge" {
                other = apply(&mut s, &[other], "livePaint.make", &json!({})).unwrap();
            }
            wrap_each(&mut s, &[(other, Some(WRAP))]);
            let blend = s.doc().unwrap().doc.parent_of(NodeId(key)).unwrap();
            let steps = s.doc().unwrap().history.undo.len();

            let (p, made) = match command {
                "livePaint.fill" => (json!({"ids": [key, other], "point": [300, 330], "color": "#00ff00"}), "group"),
                _ => (json!({"ids": [key, other]}), "id"),
            };
            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            let group = reply[made].as_u64().unwrap();
            assert!(s.doc().unwrap().doc.ancestry(NodeId(key)).unwrap().contains(&NodeId(group)), "{command}");
            assert_eq!(wrap_of(&s, group), None, "{command}");
            assert!(too_large_to_wrap(&s, group), "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}: one undo step");

            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(key)), Some(blend), "{command}: undone");
            assert_eq!([other, blend.0].map(|id| wrap_of(&s, id)), [Some(WRAP); 2], "{command}: undone");
        }
    }

    /// A path drawn in an isolated Live Paint group counts once for the type below, and leaving isolation
    /// mode adds its faces and edges. When those are too much work, the group loses its text wrap and the
    /// command that leaves isolation mode warns about it.
    #[test]
    fn leaving_isolation_drops_a_live_paint_text_wrap_past_the_work_limit() {
        for command in ["object.exitIsolation", "object.isolate"] {
            // The group with the drawn path fits, and with that path's face and edge it does not.
            let (mut s, _) = short_area_type_page(9 * vectorcraft_doc::text::MAX_WRAP_WORK / (10 * (CORNERS + 20)));
            let path = square(&mut s);
            let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            let other = ellipse(&mut s);
            run(&mut s, "object.isolate", json!({"id": group}));
            let drawn = s
                .edit("Draw", |d, _| {
                    let path = round_path(d);
                    Ok(d.insert(Some(NodeId(group)), usize::MAX, path)?.0)
                })
                .unwrap();
            assert_eq!(wrap_of(&s, group), Some(WRAP), "{command}: drawn");
            let steps = s.doc().unwrap().history.undo.len();

            let p = if command == "object.isolate" { json!({"id": other}) } else { json!({}) };
            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            assert_ne!(s.doc().unwrap().doc.parent_of(NodeId(drawn)), Some(NodeId(group)), "{command}: one of the group's sources");
            assert_eq!(wrap_of(&s, group), None, "{command}");
            assert!(too_large_to_wrap(&s, group), "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}: one undo step");

            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(drawn)), Some(NodeId(group)), "{command}: undone");
            assert_eq!(wrap_of(&s, group), Some(WRAP), "{command}: undone");
        }
    }

    /// Close Gaps With Paths makes a face of an open path in a Live Paint group. When the face and the edges
    /// are too much work for the type below, the group loses its text wrap and the reply warns about it.
    #[test]
    fn closing_live_paint_gaps_drops_a_text_wrap_past_the_work_limit() {
        // The outline of the one edge fits, and with the face it does not.
        let (mut s, _) = short_area_type_page(3 * vectorcraft_doc::text::MAX_WRAP_WORK / (4 * CORNERS));
        let open = s
            .edit("Add Path", |d, _| {
                let mut path = round_path(d);
                if let NodeKind::Path { path, .. } = &mut path.kind {
                    path.subpaths[0].closed = false;
                }
                Ok(d.insert(d.default_layer(), usize::MAX, path)?.0)
            })
            .unwrap();
        let group = apply(&mut s, &[open], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        assert_eq!(wrap_of(&s, group), Some(WRAP));
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "livePaint.gapOptions", json!({"id": group, "closeGaps": true}));
        assert_eq!(json!([reply["closed"], reply["faces"]]), json!([1, 1]));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(wrap_of(&s, group), None);
        assert!(too_large_to_wrap(&s, group));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, group), Some(WRAP));
    }

    /// Releasing Live Paint drops a source wrap that exceeds the work limit for area type inside a wrapped group.
    #[test]
    fn releasing_live_paint_drops_a_costly_wrap_inside_a_wrapped_group() {
        use vectorcraft_doc::Node;
        use vectorcraft_doc::text::MAX_WRAP_WORK;

        let (mut s, _) = short_area_type_page(5 * MAX_WRAP_WORK / (4 * CORNERS));
        let source = s
            .edit("Add Path", |d, _| {
                let path = round_path(d);
                Ok(d.insert(d.default_layer(), usize::MAX, path)?.0)
            })
            .unwrap();
        let live = apply(&mut s, &[source], "livePaint.make", &json!({})).unwrap();
        let group = s
            .edit("Group", |d, _| {
                let layer = d.default_layer();
                let members = d.children_mut(layer)?.split_off(1);
                let mut group = Node::group(d.alloc_id(), members);
                group.extras_mut().wrap = Some(WRAP);
                let id = d.insert(layer, usize::MAX, group)?.0;
                d.node_mut(NodeId(source)).unwrap().extras_mut().wrap = Some(OTHER);
                Ok(id)
            })
            .unwrap();
        run(&mut s, "select.set", json!({"ids": [live]}));
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "livePaint.release", json!({}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!([source, group].map(|id| wrap_of(&s, id)), [None, Some(WRAP)]);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!([source, group].map(|id| wrap_of(&s, id)), [Some(OTHER), Some(WRAP)]);
    }

    /// Releasing a clipping mask drops a costly group wrap and the inner wrap it exposes to the frames below.
    #[test]
    fn releasing_a_clipping_mask_drops_costly_group_and_inner_wraps() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::MAX_WRAP_WORK;
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, text) = short_area_type_page(5 * MAX_WRAP_WORK / (4 * CORNERS));
        let (group, path) = s
            .edit("Add Mask", |d, _| {
                let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                mask.set_clipping_path(true);
                let frame = d.node(NodeId(text)).unwrap().clone();
                let frame = d.reid(&frame);
                let mut path = round_path(d);
                path.extras_mut().wrap = Some(OTHER);
                let path_id = path.id.0;
                let children = vec![Arc::new(mask), Arc::new(frame), Arc::new(path)];
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                group.extras_mut().wrap = Some(WRAP);
                Ok((d.insert(d.default_layer(), usize::MAX, group)?.0, path_id))
            })
            .unwrap();
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "layer.clippingMask.toggle", json!({"id": group}));
        assert_eq!(reply["clip"], false);
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!([group, path].map(|id| wrap_of(&s, id)), [None, None]);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!([group, path].map(|id| wrap_of(&s, id)), [Some(WRAP), Some(OTHER)]);
    }

    /// A clipping path that clips to where its members overlap counts as that area for the type below, and
    /// as all its members once it is released. When that is too much work, it or the clip group with the
    /// options loses them, and each command that releases it warns about it.
    #[test]
    fn a_released_mask_of_overlapping_paths_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        // Each command, whether the clipping path is in a clip group or in the layer itself, and whether it
        // has the options or the clip group does. The members overlap in the clipping path itself or in a
        // group in it.
        for ((command, in_group, on_mask), nested) in [
            ("object.clippingMask.release", true, true),
            ("object.clippingMask.release", true, false),
            ("layer.clippingMask.toggle", true, true),
            ("layer.clippingMask.toggle", true, false),
            ("layer.clippingMask.toggle", false, true),
            ("addon.cleanup.releaseAll", true, true),
            ("addon.cleanup.releaseAll", false, true),
            ("layer.merge", false, true),
            ("layer.flatten", false, true),
        ]
        .into_iter()
        .flat_map(|row| [(row, false), (row, true)])
        {
            let case = format!("{command}, in a group {in_group}, options on the clipping path {on_mask}, nested {nested}");
            let (mut s, t, _) = type_page();
            let layer = s.doc().unwrap().doc.layers[0].id;
            let (holder, wrapped) = s
                .edit("Add Mask", |d, _| {
                    let members = [0, 1].map(|_| Arc::new(Node::path(d.alloc_id(), zigzag(COSTLY / 2), Appearance::default_art())));
                    let mut mask = Node::group(d.alloc_id(), members.into());
                    mask.extras_mut().clip_intersect = true;
                    if nested {
                        mask = Node::group(d.alloc_id(), vec![Arc::new(mask)]);
                    }
                    mask.extras_mut().wrap = on_mask.then_some(WRAP);
                    mask.set_clipping_path(true);
                    let mask_id = mask.id;
                    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                    if !in_group {
                        d.insert(Some(layer), usize::MAX, art)?;
                        d.insert(Some(layer), usize::MAX, mask)?;
                        d.node_mut(layer).unwrap().set_clips(true);
                        return Ok((layer.0, mask_id.0));
                    }
                    let children = vec![Arc::new(mask), Arc::new(art)];
                    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                    group.extras_mut().clip_wrapper = true;
                    group.extras_mut().wrap = (!on_mask).then_some(WRAP);
                    let id = d.insert(Some(layer), usize::MAX, group)?;
                    Ok((id.0, if on_mask { mask_id.0 } else { id.0 }))
                })
                .unwrap();
            crowd(&mut s, t);
            let p = match command {
                "layer.clippingMask.toggle" => json!({ "id": holder }),
                "addon.cleanup.releaseAll" => json!({"scope": "document", "groups": false, "compoundPaths": false}),
                "layer.merge" | "layer.flatten" => {
                    let above = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
                    if command == "layer.merge" { json!({"ids": [holder, above]}) } else { json!({ "id": above }) }
                }
                _ => {
                    run(&mut s, "select.set", json!({ "ids": [holder] }));
                    json!({})
                }
            };
            assert_eq!(wrap_of(&s, wrapped), Some(WRAP), "{case}: before");
            let steps = s.doc().unwrap().history.undo.len();

            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{case}: {reply}");
            assert_eq!(wrap_of(&s, wrapped), None, "{case}");
            assert!(too_large_to_wrap(&s, wrapped), "{case}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{case}: one undo step");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(wrap_of(&s, wrapped), Some(WRAP), "{case}: undone");
        }
    }

    /// An edit that takes the clipping path out of a clip group or deletes it releases the group.
    /// An overlap clipping path then counts all its members, and so does the group. The one with
    /// text wrap options loses them past the work limit, and the reply warns about it.
    #[test]
    fn a_clip_that_an_edit_releases_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        // Each command, whether the clipping path has the options or the group does, and whether the
        // members overlap in a group in the clipping path.
        for (command, on_mask, nested) in [
            ("edit.clear", false, false),
            ("layer.move", true, false),
            ("layer.move", true, true),
            ("object.ungroup", true, false),
            ("object.ungroup", true, true),
        ] {
            let case = format!("{command}, options on the clipping path {on_mask}, nested {nested}");
            let (mut s, t, _) = type_page();
            let layer = s.doc().unwrap().doc.layers[0].id;
            let (group, mask) = s
                .edit("Add Mask", |d, _| {
                    let small = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
                    let (mut mask, art) = if on_mask {
                        let members = [0, 1].map(|_| Arc::new(Node::path(d.alloc_id(), zigzag(COSTLY / 2), Appearance::default_art())));
                        let mut mask = Node::group(d.alloc_id(), members.into());
                        mask.extras_mut().clip_intersect = true;
                        if nested {
                            mask = Node::group(d.alloc_id(), vec![Arc::new(mask)]);
                        }
                        mask.extras_mut().wrap = Some(WRAP);
                        (mask, small)
                    } else {
                        (Node::path(d.alloc_id(), small, Appearance::default_art()), zigzag(COSTLY))
                    };
                    mask.set_clipping_path(true);
                    let mask_id = mask.id.0;
                    let art = Node::path(d.alloc_id(), art, Appearance::default_art());
                    let children = vec![Arc::new(mask), Arc::new(art)];
                    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                    group.extras_mut().wrap = (!on_mask).then_some(WRAP);
                    Ok((d.insert(Some(layer), usize::MAX, group)?.0, mask_id))
                })
                .unwrap();
            crowd(&mut s, t);
            let wrapped = if on_mask { mask } else { group };
            let p = match command {
                "layer.move" => json!({"ids": [mask], "target": layer.0, "place": "inside"}),
                "edit.clear" => json!({ "ids": [mask] }),
                _ => {
                    run(&mut s, "select.set", json!({ "ids": [group] }));
                    json!({"includeClipGroups": true})
                }
            };
            assert_eq!(wrap_of(&s, wrapped), Some(WRAP), "{case}: before");
            let steps = s.doc().unwrap().history.undo.len();

            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{case}: {reply}");
            assert!(!s.doc().unwrap().doc.node(NodeId(group)).is_some_and(|n| n.clips()), "{case}");
            assert_eq!(wrap_of(&s, wrapped), None, "{case}");
            assert!(too_large_to_wrap(&s, wrapped), "{case}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{case}: one undo step");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(wrap_of(&s, wrapped), Some(WRAP), "{case}: undone");
            assert!(s.doc().unwrap().doc.node(NodeId(group)).unwrap().clips(), "{case}: undone");
        }
    }

    /// Ungroup gives the members of an overlap clipping path its text wrap and releases the clip
    /// group. Deep Ungroup takes apart the clip group and passes the wrap through the nested groups.
    /// In both cases one path loses the options when the two are over the work limit.
    #[test]
    fn a_member_of_an_ungrouped_clipping_path_loses_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        for (command, deep) in [("object.ungroup", false), ("addon.cleanup.deepUngroup", true)] {
            let (mut s, t, _) = type_page();
            let (group, mask, members) = s
                .edit("Add Mask", |d, _| {
                    let members = [0, 1].map(|_| Arc::new(Node::path(d.alloc_id(), zigzag(COSTLY / 2), Appearance::default_art())));
                    let ids = [members[0].id.0, members[1].id.0];
                    let children = if deep { members.map(|member| Arc::new(Node::group(d.alloc_id(), vec![member]))) } else { members };
                    let mut mask = Node::group(d.alloc_id(), children.into());
                    mask.extras_mut().clip_intersect = true;
                    mask.extras_mut().wrap = Some(WRAP);
                    mask.set_clipping_path(true);
                    let mask_id = mask.id.0;
                    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                    let children = vec![Arc::new(mask), Arc::new(art)];
                    let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                    Ok((d.insert(d.default_layer(), usize::MAX, group)?.0, mask_id, ids))
                })
                .unwrap();
            crowd(&mut s, t);
            assert_eq!(wrap_of(&s, mask), Some(WRAP), "{command}");
            let target = if deep { group } else { mask };
            run(&mut s, "select.set", json!({ "ids": [target] }));

            let reply = run(&mut s, command, json!({"includeClipGroups": true}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            let doc = &s.doc().unwrap().doc;
            assert!(doc.node(NodeId(mask)).is_none(), "{command}");
            assert_eq!(doc.node(NodeId(group)).map(Node::clips), (!deep).then_some(false), "{command}");
            assert_eq!(members.map(|id| doc.node(NodeId(id)).is_some()), [true; 2], "{command}");
            let kept = members.iter().filter(|id| wrap_of(&s, **id) == Some(WRAP)).count();
            assert_eq!(kept, 1, "{command}: one of the two keeps the options");

            run(&mut s, "edit.undo", json!({}));
            assert_eq!(wrap_of(&s, mask), Some(WRAP), "{command}: undone");
        }
    }

    /// Ungroup exposes the clipped art to the enclosing group's text wrap. The group loses its wrap
    /// when the exposed art puts it over the work limit.
    #[test]
    fn a_group_around_an_ungrouped_clip_loses_its_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (outer, clip) = s
            .edit("Add Mask", |d, _| {
                let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                mask.set_clipping_path(true);
                let art = Node::path(d.alloc_id(), zigzag(COSTLY), Appearance::default_art());
                let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
                let clip_id = clip.id.0;
                let mut outer = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
                outer.extras_mut().wrap = Some(WRAP);
                Ok((d.insert(d.default_layer(), usize::MAX, outer)?.0, clip_id))
            })
            .unwrap();
        crowd(&mut s, t);
        assert_eq!(wrap_of(&s, outer), Some(WRAP));
        run(&mut s, "select.set", json!({"ids": [clip]}));
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "object.ungroup", json!({"includeClipGroups": true}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert!(s.doc().unwrap().doc.node(NodeId(clip)).is_none());
        assert_eq!(wrap_of(&s, outer), None);
        assert!(too_large_to_wrap(&s, outer));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, outer), Some(WRAP));
        assert!(s.doc().unwrap().doc.node(NodeId(clip)).is_some_and(Node::clips));
    }

    /// A path with a flat top, a square hole near it and [`CORNERS`] corners along the bottom.
    fn comb(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
        use craft_geom::{FillRule, PathData, Point, SubPath};
        use vectorcraft_doc::{Appearance, Node};

        let teeth = (0..CORNERS).map(|i| Point::new(450.0 - 0.6 * i as f64, if i % 2 == 0 { 440.0 } else { 400.0 }));
        let outer: Vec<Point> = [Point::new(150.0, 200.0), Point::new(450.0, 200.0)].into_iter().chain(teeth).collect();
        let hole = [(290.0, 210.0), (310.0, 210.0), (310.0, 230.0), (290.0, 230.0)].map(|(x, y)| Point::new(x, y));
        let path = PathData::new(vec![SubPath::polyline(&outer, true), SubPath::polyline(&hole, true)]);
        let mut n = Node::path(d.alloc_id(), path, Appearance::default_art());
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        n
    }

    /// Pathfinder commands and Stencil Bridges take a key out of a blend that counts as its frame. When
    /// their result is too much work for the type below, it has no text wrap and the reply warns about it.
    #[test]
    fn a_shape_made_of_a_large_blend_key_loses_a_text_wrap_past_the_work_limit() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        for command in ["object.pathfinder.unite", "object.pathfinder.exclude", "object.pathfinder.divide", "addon.cutting.bridges"] {
            let (mut s, _) = short_area_type_page(5 * vectorcraft_doc::text::MAX_WRAP_WORK / (4 * CORNERS));
            let (blend, key) = s
                .edit("Add Blend", |d, _| {
                    let large = comb(d);
                    let key = large.id.0;
                    let [a, b] = [100.0, 480.0]
                        .map(|x| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 320.0, x + 10.0, 330.0)), Appearance::default_art()));
                    let mut blend = blend_of(d, vec![a, large, b], 1);
                    blend.extras_mut().wrap = Some(WRAP);
                    Ok((d.insert(d.default_layer(), usize::MAX, blend)?.0, key))
                })
                .unwrap();
            let other = square(&mut s);
            wrap_each(&mut s, &[(other, Some(WRAP))]);
            run(&mut s, "select.set", json!({"ids": [key, other]}));
            let steps = s.doc().unwrap().history.undo.len();

            let reply = run(&mut s, command, json!({}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            let made = reply["id"].as_u64().or_else(|| reply["ids"][0].as_u64()).unwrap();
            assert_eq!([made, blend].map(|id| wrap_of(&s, id)), [None, Some(WRAP)], "{command}");
            assert!(too_large_to_wrap(&s, made), "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}: one undo step");

            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(key)), Some(NodeId(blend)), "{command}: undone");
            assert_eq!([other, blend].map(|id| wrap_of(&s, id)), [Some(WRAP); 2], "{command}: undone");
        }
    }

    /// Moving a large key out of a blend and the clipping path out of a clip group makes the key and the
    /// group too much work, each by itself. Both lose their text wrap in the one edit.
    #[test]
    fn a_blend_key_and_a_released_clip_group_lose_their_text_wraps_together() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, _) = short_area_type_page(5 * vectorcraft_doc::text::MAX_WRAP_WORK / (4 * CORNERS));
        let layer = s.doc().unwrap().doc.default_layer().unwrap();
        let (blend, key, group, mask) = s
            .edit("Add Art", |d, _| {
                let small = |d: &mut vectorcraft_doc::Document, x: f64| {
                    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 320.0, x + 10.0, 330.0)), Appearance::default_art())
                };
                let (a, large, b) = (small(d, 100.0), round_path(d), small(d, 480.0));
                let key = large.id.0;
                let mut blend = blend_of(d, vec![a, large, b], 1);
                blend.extras_mut().wrap = Some(WRAP);
                let mut mask = small(d, 300.0);
                mask.set_clipping_path(true);
                let mask_id = mask.id.0;
                let children = vec![Arc::new(mask), Arc::new(round_path(d))];
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                group.extras_mut().wrap = Some(OTHER);
                Ok((d.insert(Some(layer), usize::MAX, blend)?.0, key, d.insert(Some(layer), usize::MAX, group)?.0, mask_id))
            })
            .unwrap();
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "layer.move", json!({"ids": [key, mask], "target": layer.0, "place": "inside"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!([key, group, blend].map(|id| wrap_of(&s, id)), [None, None, Some(WRAP)]);
        assert_eq!([key, group].map(|id| too_large_to_wrap(&s, id)), [true; 2]);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!([key, group, blend].map(|id| wrap_of(&s, id)), [None, Some(OTHER), Some(WRAP)]);
    }

    /// The Shape Builder leaves a rectangle with the corners of the shape cut out of it. When that is too
    /// much work for the type below, the rectangle has no text wrap and the reply warns about it.
    #[test]
    fn a_shape_builder_rest_loses_a_text_wrap_past_the_work_limit() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, _) = short_area_type_page(5 * vectorcraft_doc::text::MAX_WRAP_WORK / (4 * CORNERS));
        let (rectangle, cut) = s
            .edit("Add Shapes", |d, _| {
                let layer = d.default_layer();
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 180.0, 480.0, 480.0)), Appearance::default_art());
                n.extras_mut().wrap = Some(WRAP);
                let rectangle = d.insert(layer, usize::MAX, n)?.0;
                let cut = comb(d);
                Ok((rectangle, d.insert(layer, usize::MAX, cut)?.0))
            })
            .unwrap();
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "shapeBuilder.merge", json!({"ids": [rectangle, cut], "points": [[300, 300]], "erase": true}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        let rest = reply["ids"][0].as_u64().unwrap();
        assert_eq!(wrap_of(&s, rest), None);
        assert!(too_large_to_wrap(&s, rest));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, rectangle), Some(WRAP));
    }

    /// Expand Compound Shape gives the area of two shapes a corner where their outlines cross. When that is
    /// too much work for the type below, the area has no text wrap and the reply warns about it.
    #[test]
    fn an_expanded_compound_shape_loses_a_text_wrap_past_the_work_limit() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, _) = short_area_type_page(3 * vectorcraft_doc::text::MAX_WRAP_WORK / (8 * CORNERS));
        // Two stars whose points alternate, so each edge of one crosses an edge of the other.
        let stars = s
            .edit("Add Stars", |d, _| {
                let layer = d.default_layer();
                let mut ids = [0; 2];
                for (first, id) in ids.iter_mut().enumerate() {
                    let corner = |i: usize| {
                        let angle = std::f64::consts::TAU * i as f64 / CORNERS as f64;
                        let radius = if i % 2 == first { 100.0 } else { 80.0 };
                        Point::new(300.0 + radius * angle.cos(), 330.0 + radius * angle.sin())
                    };
                    let corners: Vec<Point> = (0..CORNERS).map(corner).collect();
                    let path = PathData::single(SubPath::polyline(&corners, true));
                    let star = Node::path(d.alloc_id(), path, Appearance::default_art());
                    *id = d.insert(layer, usize::MAX, star)?.0;
                }
                Ok(ids)
            })
            .unwrap();
        let shape = apply(&mut s, &stars, "object.compoundShape.make", &json!({"mode": "exclude"})).unwrap();
        wrap_each(&mut s, &[(shape, Some(WRAP))]);
        run(&mut s, "select.set", json!({"ids": [shape]}));
        let steps = s.doc().unwrap().history.undo.len();

        let reply = run(&mut s, "object.compoundShape.expand", json!({}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        let area = reply["ids"][0].as_u64().unwrap();
        assert_eq!(wrap_of(&s, area), None);
        assert!(too_large_to_wrap(&s, area));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, shape), Some(WRAP));
    }

    /// Bars that stick out of both long sides of a rectangle add two corners to its outline where each
    /// side crosses them. The united outline is over the limit for taken options and larger than the two
    /// objects, so the result has no text wrap and the reply warns about it, also without any area type.
    #[test]
    fn a_result_past_the_outline_limit_has_no_text_wrap_and_a_warning() {
        use craft_geom::{FillRule, PathData, Rect, shapes};
        use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_outline_units};
        use vectorcraft_doc::{Appearance, Node};

        const BARS: usize = MAX_TAKEN_WRAP / 8 + 100;
        for command in ["object.pathfinder.unite", "object.compoundShape.expand", "addon.cutting.bridges"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let sources = s
                .edit("Add Shapes", |d, _| {
                    // The rectangle has a hole to the left of the bars, which Stencil Bridges joins to the outside.
                    let sheet = [Rect::new(-100.0, 0.0, 2.0 * BARS as f64 + 10.0, 100.0), Rect::new(-60.0, 40.0, -40.0, 60.0)];
                    let bars = (0..BARS).map(|i| Rect::new(2.0 * i as f64, -10.0, 2.0 * i as f64 + 1.0, 110.0));
                    let mut ids = [0; 2];
                    for (id, rects) in ids.iter_mut().zip([sheet.to_vec(), bars.collect()]) {
                        let path = PathData::new(rects.into_iter().flat_map(|r| shapes::rectangle(r).subpaths).collect());
                        let mut n = Node::path(d.alloc_id(), path, Appearance::default_art());
                        if let NodeKind::Path { rule, .. } = &mut n.kind {
                            *rule = FillRule::EvenOdd;
                        }
                        n.extras_mut().wrap = Some(WRAP);
                        *id = d.insert(d.default_layer(), usize::MAX, n)?.0;
                    }
                    Ok(ids)
                })
                .unwrap();
            let mut selected = sources.to_vec();
            if command == "object.compoundShape.expand" {
                // The members keep their options, so the shape gets its own.
                selected = vec![apply(&mut s, &sources, "object.compoundShape.make", &json!({"mode": "add"})).unwrap()];
                wrap_each(&mut s, &[(selected[0], Some(WRAP))]);
                assert_eq!(wrap_of(&s, selected[0]), Some(WRAP), "{command}: before");
            }
            run(&mut s, "select.set", json!({ "ids": selected }));
            let steps = s.doc().unwrap().history.undo.len();

            let reply = run(&mut s, command, json!({}));
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{command}: {reply}");
            let made = reply["id"].as_u64().or_else(|| reply["ids"][0].as_u64()).unwrap();
            assert_eq!(wrap_of(&s, made), None, "{command}");
            assert!(wrap_outline_units(s.doc().unwrap().doc.node(NodeId(made)).unwrap()) > MAX_TAKEN_WRAP, "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}: one undo step");

            run(&mut s, "edit.undo", json!({}));
            let undone: Vec<_> = selected.iter().map(|id| wrap_of(&s, *id)).collect();
            assert_eq!(undone, vec![Some(WRAP); selected.len()], "{command}: undone");
        }
    }

    /// One patch gives a clip group text wrap options, removes its clipping path and adds a small object
    /// with options of its own. The group then counts the art it clipped, which is over the work limit, so
    /// it loses the options and the small object keeps them.
    #[test]
    fn a_patch_that_wraps_a_clip_group_and_releases_it_drops_the_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (group, mask) = s
            .edit("Add Mask", |d, _| {
                let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                mask.set_clipping_path(true);
                let mask_id = mask.id.0;
                let art = Node::path(d.alloc_id(), zigzag(COSTLY), Appearance::default_art());
                let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
                Ok((d.insert(Some(layer), usize::MAX, group)?.0, mask_id))
            })
            .unwrap();
        crowd(&mut s, t);
        let other = square(&mut s);
        let mut small = run(&mut s, "document.node", json!({ "id": other }));
        small["wrap"] = json!(OTHER);
        // Sent without its children, the group keeps the ones it has.
        let mut wrapped = run(&mut s, "document.node", json!({ "id": group }));
        wrapped["wrap"] = json!(WRAP);
        wrapped["kind"].as_object_mut().unwrap().remove("children");
        let base = run(&mut s, "document.inspect", json!({}));
        let steps = s.doc().unwrap().history.undo.len();

        let patch = json!({
            "uid": base["uid"], "revision": base["revision"], "identity": base["identity"],
            "remove": [mask], "replace": [wrapped], "insert": [{"parent": layer.0, "node": small}],
        });
        let reply = run(&mut s, "document.patch", patch);
        assert!(reply["previewWarning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(reply["warning"], reply["previewWarning"]);
        let added = reply["ids"][0].as_u64().unwrap();
        assert!(!s.doc().unwrap().doc.node(NodeId(group)).unwrap().clips());
        assert_eq!([group, added].map(|id| wrap_of(&s, id)), [None, Some(OTHER)]);
        assert!(too_large_to_wrap(&s, group));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);

        run(&mut s, "edit.undo", json!({}));
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(NodeId(group)).unwrap().clips());
        assert_eq!([mask, added].map(|id| doc.node(NodeId(id)).is_some()), [true, false]);
    }

    /// An original shape of a Shaper Group that `object.transform` moves wholly outside the group, with
    /// `releaseOutside`, takes the group's text wrap options along when the document is just within the work
    /// limit. The shape in the group counted for the type below before it left.
    #[test]
    fn a_large_shape_moved_outside_its_shaper_group_keeps_a_text_wrap_near_the_work_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_WRAP_WORK, wrap_work};
        use vectorcraft_doc::{Appearance, Node, shaper};

        // The large shape counts for its corners, its fill and its stroke.
        let (mut s, _) = short_area_type_page(MAX_WRAP_WORK / (3 * CORNERS + 100));
        let (group, large) = s
            .edit("Add Shaper Group", |d, _| {
                let large = round_path(d);
                let id = large.id.0;
                let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(150.0, 250.0, 160.0, 260.0)), Appearance::default_art());
                let mut sources = Node::group(d.alloc_id(), vec![Arc::new(small), Arc::new(large)]);
                sources.name = Some(shaper::SOURCES.into());
                sources.opacity = 0.0;
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(sources)]);
                group.extras_mut().shaper = Some(Box::default());
                group.extras_mut().wrap = Some(WRAP);
                Ok((d.insert(d.default_layer(), usize::MAX, group)?.0, id))
            })
            .unwrap();
        let shift =
            |s: &mut Session, dy: f64| run(s, "object.transform", json!({"matrix": [1, 0, 0, 1, 0, dy], "ids": [large], "releaseOutside": true}));
        // A small move makes the drawn fills and strokes of the group.
        assert_eq!(shift(&mut s, 1.0).get("warning"), None);
        assert!(s.doc().unwrap().doc.ancestry(NodeId(large)).unwrap().contains(&NodeId(group)));
        assert!(wrap_work(&s.doc().unwrap().doc) > MAX_WRAP_WORK * 3 / 4);
        let steps = s.doc().unwrap().history.undo.len();

        assert_eq!(shift(&mut s, 300.0).get("warning"), None);
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(NodeId(large)), d.parent_of(NodeId(group)));
        assert_eq!([group, large].map(|id| wrap_of(&s, id)), [Some(WRAP); 2]);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!([group, large].map(|id| wrap_of(&s, id)), [Some(WRAP), None], "undone");
    }

    /// A path that joins Live Paint adds faces and edges to the outline that the type below wraps
    /// around. The group loses its wrap when the larger outline exceeds the work limit.
    #[test]
    fn live_paint_loses_its_text_wrap_when_a_blend_key_makes_its_outline_too_large() {
        use vectorcraft_doc::text::{MAX_WRAP_WORK, wrap_work};

        // The new face alone contributes one unit per corner to each frame.
        let (mut s, _) = short_area_type_page(5 * MAX_WRAP_WORK / (4 * CORNERS));
        let path = square(&mut s);
        let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        let key = add_round_key(&mut s, None);
        assert!(wrap_work(&s.doc().unwrap().doc) < MAX_WRAP_WORK / 10);

        let reply = run(&mut s, "layer.move", json!({"ids": [key], "target": group, "place": "inside"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(reply["ids"], json!([group]));
        assert_eq!(wrap_of(&s, group), None);
        let mut trial = (*s.doc().unwrap().doc).clone();
        let group_id = NodeId(group);
        let sources = trial.parent_of(NodeId(key)).unwrap();
        assert_eq!(trial.parent_of(sources), Some(group_id));
        assert!(!trial.node(sources).unwrap().visible);
        trial.node_mut(group_id).unwrap().extras_mut().wrap = Some(WRAP);
        assert!(wrap_work(&trial) > MAX_WRAP_WORK + MAX_WRAP_WORK / 5);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(wrap_of(&s, group), Some(WRAP));
    }

    /// A plain group counts a member boundary even when its rectangle has the same outline size
    /// as the Intertwine group's bounds. That boundary can put the wrap over budget.
    #[test]
    fn an_intertwine_group_loses_its_text_wrap_when_a_member_boundary_exceeds_the_limit() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::text::{MAX_WRAP_WORK, changed_wrap_copy_units, wrap_outline_units};
        use vectorcraft_doc::{Appearance, Node};

        const FRAMES: usize = 99;
        let (mut s, text) = short_area_type_page(FRAMES);
        let before = s.doc().unwrap().doc.clone();
        let (group, moved) = s
            .edit("Add Wraps", |d, _| {
                // Count each outline once and once per frame. The Intertwine group costs six
                // units and the filler path costs its anchors plus two.
                let anchors = MAX_WRAP_WORK / (FRAMES + 1) - 8;
                let mut filler = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                filler.extras_mut().wrap = Some(OTHER);
                let layer = d.default_layer();
                d.insert(layer, usize::MAX, filler)?;

                let children = [100.0, 130.0]
                    .map(|x| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + 10.0, 110.0)), Appearance::default_art())));
                let moved = children[1].id.0;
                let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: children.into() });
                group.opacity = 0.5;
                group.extras_mut().wrap = Some(WRAP);
                Ok((d.insert(layer, usize::MAX, group)?.0, moved))
            })
            .unwrap();
        let wrapped = s.doc().unwrap().doc.clone();
        assert_eq!(changed_wrap_copy_units(&before, &wrapped), MAX_WRAP_WORK);

        let reply = run(&mut s, "layer.move", json!({"ids": [moved], "target": text, "place": "below"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(wrap_of(&s, group), None);
        let mut trial = (*s.doc().unwrap().doc).clone();
        let group = NodeId(group);
        let plain = trial.node_mut(group).unwrap();
        assert!(matches!(plain.kind, NodeKind::Group { clip: false, .. }));
        assert_eq!(wrap_outline_units(plain), wrap_outline_units(wrapped.node(group).unwrap()));
        plain.extras_mut().wrap = Some(WRAP);
        assert_eq!(changed_wrap_copy_units(&wrapped, &trial), MAX_WRAP_WORK + FRAMES + 1);
    }

    /// An object that a clip group clips is not part of the outline type wraps around. When a large one
    /// moves in among area type that the group clips, the object loses its options and the group keeps its.
    #[test]
    fn a_clip_group_keeps_its_text_wrap_when_a_large_object_moves_into_it() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        let (mut s, t, _) = type_page();
        let (group, large) = s
            .edit("Add", |d, _| {
                let text = d.node(NodeId(t)).unwrap().clone();
                let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
                let mut children = vec![Arc::new(clip)];
                children.extend((0..=vectorcraft_doc::text::MAX_WRAP_WORK / COSTLY).map(|_| Arc::new(d.reid(&text))));
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                group.extras_mut().wrap = Some(WRAP);
                let keys = costly_sources(d, [Some(OTHER); 4]);
                let large = keys[3].id.0;
                let blend = blend_of(d, keys.into(), 1);
                let layer = d.default_layer();
                let group = d.insert(layer, usize::MAX, group)?.0;
                d.insert(layer, usize::MAX, blend)?;
                Ok((group, large))
            })
            .unwrap();
        let reply = run(&mut s, "layer.move", json!({"ids": [large], "target": group, "place": "inside"}));
        assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{reply}");
        assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(large)), Some(NodeId(group)));
        assert_eq!([group, large].map(|id| wrap_of(&s, id)), [Some(WRAP), None]);
    }

    /// Expand makes a plain group of a live object, whose outline is that of all its art. The group has
    /// no text wrap when that is too much work for all the area type below, and Expand goes ahead with a
    /// warning.
    #[test]
    fn expand_drops_a_text_wrap_past_the_work_limit() {
        use std::sync::Arc;

        use vectorcraft_doc::{Appearance, Node};

        let object_only = json!({"fill": false, "stroke": false});
        for (command, p, blended) in
            [("object.blend.expand", json!({}), true), ("object.expand", object_only.clone(), true), ("object.expand", object_only, false)]
        {
            let name = format!("{command}, blend {blended}");
            let (mut s, t, _) = type_page();
            let made = s
                .edit("Add", |d, _| {
                    let mut made = if blended {
                        // The steps together have as many anchors as one costly path.
                        let keys = [0.0, 100.0].map(|at| {
                            let mut path = zigzag(100);
                            path.transform(craft_geom::Affine::translate((at, at)));
                            Node::path(d.alloc_id(), path, Appearance::default_art())
                        });
                        blend_of(d, keys.into(), 188)
                    } else {
                        let children = costly_sources(d, [None; 4]).map(Arc::new).into();
                        Node::new(d.alloc_id(), NodeKind::Intertwine { children })
                    };
                    made.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok(d.insert(layer, usize::MAX, made)?.0)
                })
                .unwrap();
            crowd(&mut s, t);
            run(&mut s, "select.set", json!({"ids": [made]}));
            let reply = run(&mut s, command, p);
            assert!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{name}: {reply}");
            let group = s.doc().unwrap().doc.node(NodeId(made)).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }), "{name}");
            assert!(!group.holds_text_wrap(), "{name}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(wrap_of(&s, made), Some(WRAP), "{name}: undone");
        }
    }

    /// The type below wraps around the bounds of a gradient mesh, and around each piece of the group it
    /// expands into. A small mesh keeps its options. When the pieces are too much work for all the area type
    /// below, the group loses them, and the mesh is expanded with a warning. The pieces overlap in a group
    /// without the options, and meet in one with them.
    #[test]
    fn an_expanded_gradient_mesh_drops_a_text_wrap_past_the_work_limit() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::Color;
        use vectorcraft_doc::{GradientMesh, Node, live::mesh_piece_nodes};

        for (command, p) in [("object.mesh.expand", json!({})), ("object.expand", json!({"fill": false, "stroke": false}))] {
            for (patches, kept) in [(1, true), (9, false)] {
                let name = format!("{command}, {patches} x {patches}");
                let (mut s, t, _) = type_page();
                let made = s
                    .edit("Add", |d, _| {
                        let square = shapes::rectangle(Rect::new(0.0, 450.0, 90.0, 540.0));
                        let shade = |p: craft_geom::Point| (Color::rgb((p.x / 90.0) as f32, ((p.y - 450.0) / 90.0) as f32, 0.5), 1.0);
                        let mesh = GradientMesh::for_path_with(&square, patches, patches, &shade).unwrap();
                        let mut mesh = Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
                        mesh.extras_mut().wrap = Some(WRAP);
                        let layer = d.default_layer();
                        Ok(d.insert(layer, usize::MAX, mesh)?.0)
                    })
                    .unwrap();
                if !kept {
                    crowd(&mut s, t);
                }
                let Some(NodeKind::Mesh(mesh)) = s.doc().unwrap().doc.node(NodeId(made)).map(|n| n.kind.clone()) else { panic!("{name}") };
                let pieces = mesh_piece_nodes(&mesh, if kept { mesh.pieces(8) } else { mesh.overlapping_pieces(8) });
                run(&mut s, "select.set", json!({"ids": [made]}));
                let reply = run(&mut s, command, p.clone());
                assert_eq!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), !kept, "{name}: {reply}");
                let group = s.doc().unwrap().doc.node(NodeId(made)).unwrap();
                assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }), "{name}");
                assert_eq!(group.extras().wrap, kept.then_some(WRAP), "{name}");
                let children = group.children().unwrap();
                assert_eq!(children.len(), pieces.len(), "{name}");
                for (child, piece) in children.iter().zip(&pieces) {
                    assert_eq!(child.path_data(), piece.path_data(), "{name}");
                }
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(wrap_of(&s, made), Some(WRAP), "{name}: undone");
            }
        }
    }

    /// The pieces of an expanded gradient mesh that are too many to join take a negative offset or an
    /// inverted wrap off the group they make, or off the group that the mesh was in, with a warning. They
    /// overlap then, as those of a mesh without a text wrap do. Few pieces keep the options, and so does a
    /// positive offset.
    #[test]
    fn an_expanded_gradient_mesh_drops_a_text_wrap_its_pieces_are_too_many_to_join_for() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_color::Color;
        use vectorcraft_doc::{GradientMesh, Node, TextWrap, live::mesh_piece_nodes};

        let near = TextWrap { offset: -2.0, invert: false };
        let commands = [("object.mesh.expand", json!({})), ("object.expand", json!({"fill": false, "stroke": false}))];
        for (command, p) in &commands {
            for (patches, wrap, kept) in [(1, near, true), (3, near, false), (3, INVERTED, false), (3, WRAP, true)] {
                for grouped in [false, true] {
                    let name = format!("{command}, {patches} x {patches}, {wrap:?}, in a group: {grouped}");
                    let (mut s, _, _) = type_page();
                    let (mesh, holder) = s
                        .edit("Add", |d, _| {
                            let square = shapes::rectangle(Rect::new(0.0, 450.0, 90.0, 540.0));
                            let shade = |p: craft_geom::Point| (Color::rgb((p.x / 90.0) as f32, ((p.y - 450.0) / 90.0) as f32, 0.5), 1.0);
                            let mesh = GradientMesh::for_path_with(&square, patches, patches, &shade).unwrap();
                            let id = d.alloc_id();
                            let mut art = Node::new(id, NodeKind::Mesh(mesh));
                            if grouped {
                                art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(art)]);
                            }
                            art.extras_mut().wrap = Some(wrap);
                            let layer = d.default_layer();
                            Ok((id, d.insert(layer, usize::MAX, art)?.0))
                        })
                        .unwrap();
                    let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(mesh).map(|n| n.kind.clone()) else { panic!("{name}") };
                    let [meeting, overlapping] = [m.pieces(8), m.overlapping_pieces(8)].map(|pieces| {
                        mesh_piece_nodes(&m, pieces).iter().filter_map(|n| n.path_data().cloned()).collect::<Vec<craft_geom::PathData>>()
                    });
                    assert_ne!(meeting, overlapping, "{name}");
                    run(&mut s, "select.set", json!({"ids": [mesh.0]}));
                    let reply = run(&mut s, command, p.clone());
                    assert_eq!(reply["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), !kept, "{name}: {reply}");
                    assert_eq!(wrap_of(&s, holder), kept.then_some(wrap), "{name}");
                    let doc = &s.doc().unwrap().doc;
                    let pieces = doc.node(mesh).unwrap().children().unwrap();
                    let outlines: Vec<_> = pieces.iter().filter_map(|n| n.path_data().cloned()).collect();
                    assert_eq!(outlines, if kept { meeting } else { overlapping }, "{name}");
                    run(&mut s, "edit.undo", json!({}));
                    assert_eq!(wrap_of(&s, holder), Some(wrap), "{name}: undone");
                }
            }
        }
    }

    /// Merge Selected with the rows of a layer and of an object in a live object or compound path of
    /// that layer moves the object into the layer with the text wrap options it gave that object. One
    /// Undo brings back what was there. An Intertwine group left with one member gives them to that
    /// member, with the lines of the type below as before the group was made.
    #[test]
    fn merge_selected_keeps_the_text_wrap_of_an_object_in_a_live_object() {
        for command in ["object.compoundPath.make", "object.blend.make", "object.intertwine.make", "livePaint.make"] {
            let (mut s, t, plain) = type_page();
            let mut sources = vec![ellipse(&mut s), square(&mut s)];
            if command == "object.blend.make" {
                // Two objects are left to blend.
                sources.push(ellipse(&mut s));
            }
            wrap_each(&mut s, &sources.iter().map(|id| (*id, Some(WRAP))).collect::<Vec<_>>());
            let around = lines(&s, t);
            apply(&mut s, &sources, command, &json!({}));
            let made = above_type(&s).0[0];
            let before = (above_type(&s), lines(&s, t));
            assert_eq!(before.0, (vec![made], vec![(made, WRAP)]), "{command}");

            let layer = s.doc().unwrap().doc.layers[0].id.0;
            let steps = s.doc().unwrap().history.undo.len();
            run(&mut s, "layer.highlight", json!({"ids": [sources[1], layer]}));
            run(&mut s, "layer.merge", json!({}));
            let alone = command == "object.intertwine.make";
            let rest = if alone { sources[0] } else { made };
            assert_eq!(above_type(&s), (vec![rest, sources[1]], vec![(rest, WRAP), (sources[1], WRAP)]), "{command}");
            assert_ne!(lines(&s, t), plain, "{command}");
            if alone {
                assert_eq!(lines(&s, t), around, "{command}");
            }
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{command}: undone");
        }
    }

    /// Merge Selected leaves an object of a compound path the text wrap options of its own, and gives
    /// it none when neither has any.
    #[test]
    fn merge_selected_gives_no_text_wrap_over_the_objects_own_and_none_from_a_path_without() {
        for (own, given) in [(Some(OTHER), Some(WRAP)), (Some(OTHER), None), (None, None)] {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[1], own)]);
            let made = apply(&mut s, &sources, "object.compoundPath.make", &json!({})).unwrap();
            wrap_each(&mut s, &[(made, given)]);
            let layer = s.doc().unwrap().doc.layers[0].id.0;
            run(&mut s, "layer.merge", json!({"ids": [sources[1], layer]}));
            assert_eq!(above_type(&s).0, [made, sources[1]], "{own:?}, {given:?}");
            assert_eq!((wrap_of(&s, made), wrap_of(&s, sources[1])), (given, own), "{own:?}, {given:?}");
        }
    }

    /// A path of a compound path in an Intertwine group takes the text wrap options that the Intertwine
    /// group has when it leaves both, in the Layers panel or in a new group. One that stays in the
    /// Intertwine group takes none, so Release Text Wrap on that group leaves none behind.
    #[test]
    fn an_object_that_leaves_nested_live_objects_takes_their_text_wrap() {
        let nested = || {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            let compound = apply(&mut s, &sources[..2], "object.compoundPath.make", &json!({})).unwrap();
            let group = apply(&mut s, &[compound, sources[2]], "object.intertwine.make", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]));
            (s, t, plain, sources, compound, group)
        };

        let (mut s, t, plain, sources, _, group) = nested();
        run(&mut s, "layer.move", json!({"ids": [sources[1]], "target": group, "place": "above"}));
        assert_eq!(above_type(&s), (vec![group, sources[1]], vec![(group, WRAP), (sources[1], WRAP)]));
        assert_ne!(lines(&s, t), plain);

        let (mut s, _, _, _, compound, group) = nested();
        let outside = square(&mut s);
        let made = apply(&mut s, &[compound, outside], "object.group", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group, made], vec![(group, WRAP), (compound, WRAP)]));

        let (mut s, t, plain, sources, compound, group) = nested();
        run(&mut s, "layer.move", json!({"ids": [sources[1]], "target": compound, "place": "above"}));
        assert_eq!(above_type(&s).1, [(group, WRAP)]);
        run(&mut s, "object.textWrap.release", json!({"ids": [group]}));
        assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain));
    }

    /// A path in an envelope inside another envelope takes the outer one's text wrap options when it
    /// leaves both, unless the inner envelope is hidden. A hidden one gives the path options of its own.
    #[test]
    fn a_path_in_a_hidden_live_object_takes_no_text_wrap_from_around_it() {
        for (visible, inner_wrap, taken) in
            [(true, None, Some(WRAP)), (false, None, None), (true, Some(OTHER), Some(OTHER)), (false, Some(OTHER), Some(OTHER))]
        {
            let name = format!("shown {visible}, inner options {inner_wrap:?}");
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            let warp = json!({"style": "arc", "bend": 20});
            let inner = apply(&mut s, &sources, "object.envelope.makeWithWarp", &warp).unwrap();
            let outer = apply(&mut s, &[inner], "object.envelope.makeWithWarp", &warp).unwrap();
            wrap_each(&mut s, &[(outer, Some(WRAP)), (inner, inner_wrap)]);
            run(&mut s, "object.setProps", json!({"ids": [inner], "visible": visible}));
            assert_eq!([outer, inner, sources[1]].map(|id| wrap_of(&s, id)), [Some(WRAP), inner_wrap, None], "{name}: before");

            run(&mut s, "layer.move", json!({"ids": [sources[1]], "target": outer, "place": "above"}));
            assert_eq!(above_type(&s).0, [outer, sources[1]], "{name}");
            assert_eq!([outer, inner, sources[1]].map(|id| wrap_of(&s, id)), [Some(WRAP), inner_wrap, taken], "{name}");
        }
    }

    /// A member of an Intertwine group that a command combines with an object outside the group takes the
    /// group's text wrap options along, so what the command makes has them: on itself, or on the objects
    /// in the group that Make Opacity Mask makes.
    #[test]
    fn a_member_combined_with_an_object_outside_takes_the_text_wrap_of_its_group() {
        let commands = ["object.compoundPath.make", "livePaint.make", "object.pathfinder.unite", "symbol.new", "transparency.makeOpacityMask"];
        for command in commands {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            let group = apply(&mut s, &sources, "object.intertwine.make", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]), "{command}: before");
            let outside = ellipse(&mut s);
            wrap_each(&mut s, &[(outside, Some(WRAP))]);
            let mut combined = vec![sources[1], outside];
            if command == "transparency.makeOpacityMask" {
                combined.push(square(&mut s));
            }

            apply(&mut s, &combined, command, &json!({}));
            let (ids, wraps) = above_type(&s);
            let [_, made] = ids[..] else { panic!("{command}: the group and one object, got {ids:?}") };
            let on = if command == "transparency.makeOpacityMask" { combined[..2].to_vec() } else { vec![made] };
            let expected: Vec<_> = std::iter::once(group).chain(on).map(|id| (id, WRAP)).collect();
            assert_eq!(wraps, expected, "{command}");
            if command == "symbol.new" {
                apply(&mut s, &[made], "symbol.breakLink", &json!({}));
                let released: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
                assert_eq!(released, [WRAP; 3], "{command}: the group and both objects of the symbol");
            }
        }
    }

    /// A blend that takes more keys and a path that joins a Live Paint group take the text wrap options
    /// of the Intertwine group they leave. The members that stay take none.
    #[test]
    fn a_blend_or_path_that_joins_others_takes_the_text_wrap_of_the_group_it_leaves() {
        let page = || {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            (s, sources)
        };

        let (mut s, sources) = page();
        let blend = apply(&mut s, &sources[..2], "object.blend.make", &json!({"steps": 2})).unwrap();
        let group = apply(&mut s, &[blend, sources[2], sources[3]], "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]));
        let outside = ellipse(&mut s);
        let made = apply(&mut s, &[blend, outside], "object.blend.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group, made], vec![(group, WRAP), (made, WRAP)]));

        let (mut s, sources) = page();
        let group = apply(&mut s, &sources, "object.intertwine.make", &json!({})).unwrap();
        let outside = ellipse(&mut s);
        let target = apply(&mut s, &[outside], "livePaint.make", &json!({})).unwrap();
        apply(&mut s, &[sources[1], target], "livePaint.merge", &json!({}));
        assert_eq!(above_type(&s), (vec![group, target], vec![(group, WRAP), (sources[1], WRAP)]));
    }

    /// A path past the outline limit has the text wrap options of the compound path it leaves.
    #[test]
    fn a_large_path_takes_the_text_wrap_of_the_compound_path_it_leaves() {
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        ellipse(&mut s);
        let small = ellipse(&mut s);
        let large = s
            .edit("Add", |d, _| {
                let n = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                let layer = d.default_layer();
                Ok(d.insert(layer, 2, n)?)
            })
            .unwrap()
            .0;
        wrap_each(&mut s, &[(small, Some(WRAP)), (large, Some(WRAP))]);
        let compound = apply(&mut s, &[small, large], "object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(above_type(&s).1, [(compound, WRAP)]);
        run(&mut s, "layer.move", json!({"ids": [large], "target": compound, "place": "above"}));
        assert_eq!(above_type(&s).1, [(compound, WRAP), (large, WRAP)]);
    }

    /// A path past the outline limit that was drawn in a Live Paint group has the group's text wrap
    /// options when it leaves the group, whose outline held the path's until then.
    #[test]
    fn a_large_path_takes_the_text_wrap_of_the_live_paint_group_it_leaves() {
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        for command in ["layer.move", "layer.merge", "layer.collectInNew", "node.move"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let path = ellipse(&mut s);
            let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
            let large = s
                .edit("Draw", |d, _| {
                    let n = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                    let at = d.children(Some(NodeId(group))).map_or(0, Vec::len);
                    Ok(d.insert(Some(NodeId(group)), at, n)?)
                })
                .unwrap()
                .0;
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            assert_eq!((wrap_of(&s, group), wrap_of(&s, large)), (Some(WRAP), None), "{command}");

            let layer = s.doc().unwrap().doc.layers[0].id.0;
            let params = match command {
                "layer.move" => json!({"ids": [large], "target": group, "place": "above"}),
                "layer.merge" => json!({"ids": [large, layer]}),
                "layer.collectInNew" => json!({"ids": [large]}),
                _ => json!({"id": large, "parent": layer}),
            };
            run(&mut s, command, params);
            assert_ne!(s.doc().unwrap().doc.parent_of(NodeId(large)), Some(NodeId(group)), "{command}");
            assert_eq!((wrap_of(&s, group), wrap_of(&s, large)), (Some(WRAP), Some(WRAP)), "{command}");
        }
    }

    /// Make Compound Path of a wrapped clip group takes its text wrap options, and none when the paths
    /// it holds are past the outline limit, which its clipping path is not.
    #[test]
    fn a_compound_path_of_a_large_clip_group_has_no_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        for (anchors, takes) in [(100, true), (MAX_TAKEN_WRAP, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            s.edit("Add", |d, sel| {
                let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                mask.set_clipping_path(true);
                let content = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, group)?]);
                Ok(())
            })
            .unwrap();
            let made = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
            let mut wraps = vec![];
            s.doc().unwrap().doc.layers[0].children().unwrap()[0].walk(&mut |n| wraps.extend(n.extras().wrap.map(|w| (n.id.0, w))));
            assert_eq!(wraps, if takes { vec![(made, WRAP)] } else { vec![] }, "{anchors} anchors");
        }
    }

    /// Make Compound Path takes the text wrap options of a group among the objects it searches when the
    /// group is shown. Type does not wrap around the paths in a hidden group, or in a group in a hidden
    /// one, so the compound path has none from there. The paths there keep options of their own, and take
    /// those of a compound path or compound shape that they are in.
    #[test]
    fn a_compound_path_takes_no_text_wrap_from_a_hidden_group() {
        let (group, compound) = ("object.group", "object.compoundPath.make");
        // Options go on `holder`: the two paths (0), what `command` makes of them (1), or the group around
        // that (2), which is hidden or shown.
        for (command, visible, holder, takes) in [
            (group, true, 1, true),
            (group, false, 1, false),
            (group, true, 2, true),
            (group, false, 2, false),
            (group, false, 0, true),
            (compound, false, 1, true),
            (compound, false, 2, false),
            ("object.compoundShape.make", false, 1, true),
        ] {
            let name = format!("{command}, shown {visible}, options on {holder}");
            let (mut s, t, plain) = type_page();
            let paths = [ellipse(&mut s), square(&mut s)];
            let inner = apply(&mut s, &paths, command, &json!({})).unwrap();
            let middle = apply(&mut s, &[inner], "object.group", &json!({})).unwrap();
            let outer = apply(&mut s, &[middle], "object.group", &json!({})).unwrap();
            let on = [paths.to_vec(), vec![inner], vec![middle]][holder].clone();
            wrap_each(&mut s, &on.iter().map(|id| (*id, Some(WRAP))).collect::<Vec<_>>());
            assert_ne!(lines(&s, t), plain, "{name}: before");
            run(&mut s, "object.setProps", json!({"ids": [middle], "visible": visible}));
            assert_eq!(lines(&s, t) == plain, !visible, "{name}: before");

            let steps = s.doc().unwrap().history.undo.len();
            let made = apply(&mut s, &[outer], "object.compoundPath.make", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{name}: one undo step");
            let wraps = if takes { vec![(made, WRAP)] } else { vec![] };
            assert_eq!(above_type(&s), (vec![made], wraps), "{name}");
            assert_eq!(lines(&s, t) != plain, takes, "{name}");
        }
    }

    /// A path drawn in a Live Paint group has the group's text wrap options when it is copied out of it.
    /// The faces of the group take none.
    #[test]
    fn a_path_drawn_in_a_live_paint_group_takes_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let path = ellipse(&mut s);
        let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        run(&mut s, "object.isolate", json!({"id": group}));
        let drawn = square(&mut s);
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(NodeId(drawn)), Some(NodeId(group)));
        let face = vectorcraft_tools::builder::faces(d.node(NodeId(group)).unwrap())[0].id.0;
        for (id, wrap) in [(drawn, Some(WRAP)), (face, None)] {
            apply(&mut s, &[id], "edit.copy", &json!({}));
            let copied: Vec<_> = s.clipboard.nodes.iter().map(|n| n.extras().wrap).collect();
            assert_eq!(copied, [wrap], "object {id}");
        }
    }

    /// A path past the outline limit drawn in a Live Paint group, by itself or in a compound path, has the
    /// group's text wrap options when it moves out: the group's outline counted the path before the move.
    #[test]
    fn a_large_path_moved_out_of_a_live_paint_group_takes_its_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{FillRule, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        for (command, in_compound) in [
            ("layer.move", false),
            ("layer.move", true),
            ("node.move", false),
            ("node.move", true),
            ("layer.collectInNew", false),
            ("object.arrange.sendToCurrentLayer", false),
        ] {
            let (mut s, _, _) = type_page();
            let path = ellipse(&mut s);
            let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
            let large = s
                .edit("Add", |d, _| {
                    let mut n = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                    let id = n.id.0;
                    if in_compound {
                        let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                        let children = vec![Arc::new(small), Arc::new(n)];
                        n = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
                    }
                    d.insert(Some(NodeId(group)), usize::MAX, n)?;
                    Ok(id)
                })
                .unwrap();
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            assert_eq!(wrap_of(&s, large), None, "{command}, in a compound path {in_compound}: before");
            let layer = s.doc().unwrap().doc.layers[0].id.0;
            let p = match command {
                "layer.move" => json!({"ids": [large], "target": group, "place": "above"}),
                "node.move" => json!({"id": large, "parent": layer}),
                "layer.collectInNew" => json!({ "ids": [large] }),
                _ => json!({}),
            };
            apply(&mut s, &[large], command, &p);
            let around = s.doc().unwrap().doc.ancestry(NodeId(large)).unwrap();
            assert!(!around.contains(&NodeId(group)), "{command}, in a compound path {in_compound}: moved out");
            assert_eq!([large, group].map(|id| wrap_of(&s, id)), [Some(WRAP); 2], "{command}, in a compound path {in_compound}");
        }
    }

    /// Release Text Wrap on a Live Paint group takes the options off its paths and the art drawn in it,
    /// and leaves a face the ones it has of its own.
    #[test]
    fn a_live_paint_face_keeps_its_text_wrap_when_the_groups_is_released() {
        let (mut s, _, _) = type_page();
        let path = ellipse(&mut s);
        let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
        run(&mut s, "object.isolate", json!({"id": group}));
        let drawn = square(&mut s);
        let face = vectorcraft_tools::builder::faces(s.doc().unwrap().doc.node(NodeId(group)).unwrap())[0].id.0;
        wrap_each(&mut s, &[(group, Some(WRAP)), (path, Some(WRAP)), (drawn, Some(WRAP)), (face, Some(OTHER))]);
        let wraps = |s: &Session| [group, path, drawn, face].map(|id| wrap_of(s, id));
        assert_eq!(wraps(&s), [Some(WRAP), Some(WRAP), Some(WRAP), Some(OTHER)]);
        run(&mut s, "object.textWrap.release", json!({"ids": [group]}));
        assert_eq!(wraps(&s), [None, None, None, Some(OTHER)]);
    }

    /// Release Compound Shape gives the members the options set on the shape, and leaves them theirs
    /// when it has none.
    #[test]
    fn releasing_a_compound_shape_gives_its_text_wrap_to_the_members() {
        for shape in [None, Some(OTHER)] {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            apply(&mut s, &sources, "object.compoundShape.make", &json!({}));
            let made = above_type(&s).0[0];
            wrap_each(&mut s, &[(made, shape)]);
            apply(&mut s, &[made], "object.compoundShape.release", &json!({}));
            assert_eq!(above_type(&s).1, sources.map(|id| (id, shape.unwrap_or(WRAP))), "{shape:?}");
        }
    }

    /// Expand Compound Shape gives its result the options set on the shape, whatever its members have.
    #[test]
    fn expanding_a_compound_shape_keeps_its_own_text_wrap() {
        for members in [[Some(WRAP), Some(WRAP)], [Some(WRAP), None], [None, None]] {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[0], members[0]), (sources[1], members[1])]);
            apply(&mut s, &sources, "object.compoundShape.make", &json!({}));
            let shape = above_type(&s).0[0];
            wrap_each(&mut s, &[(shape, Some(OTHER))]);
            apply(&mut s, &[shape], "object.compoundShape.expand", &json!({}));
            let (ids, wraps) = above_type(&s);
            let [made] = ids[..] else { panic!("{members:?}: one object, got {ids:?}") };
            assert_eq!(wraps, [(made, OTHER)], "{members:?}");
        }
    }

    /// The boundary of a Repeater does not count among the objects it repeats, and keeps its own text
    /// wrap options through Make and Release.
    #[test]
    fn a_repeater_takes_the_text_wrap_of_its_shapes_and_not_of_its_boundary() {
        for boundary_wrap in [None, Some(OTHER)] {
            let (mut s, t, plain) = type_page();
            let dot = run(&mut s, "shape.rectangle", json!({"x": 160, "y": 110, "width": 20, "height": 20}))["id"].as_u64().unwrap();
            let boundary = ellipse(&mut s);
            wrap_each(&mut s, &[(dot, Some(WRAP)), (boundary, boundary_wrap)]);
            let before = (above_type(&s), lines(&s, t));
            let made = apply(&mut s, &[dot, boundary], "object.repeater.make", &json!({ "boundary": boundary })).unwrap();
            let kept = boundary_wrap.map(|w| (boundary, w));
            assert_eq!(above_type(&s).1, std::iter::once((made, WRAP)).chain(kept).collect::<Vec<_>>(), "{boundary_wrap:?}");
            assert_ne!(lines(&s, t), plain, "{boundary_wrap:?}");
            apply(&mut s, &[made], "object.repeat.release", &json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{boundary_wrap:?}: released");
        }
    }

    /// Make with Top Object takes the text wrap options of the content. Those of the path on top go
    /// with it, and the path Release makes of the envelope's shape has none.
    #[test]
    fn an_envelope_from_a_top_object_takes_the_text_wrap_of_its_content() {
        let (mut s, t, plain) = type_page();
        let (content, top) = (ellipse(&mut s), square(&mut s));
        wrap_each(&mut s, &[(content, Some(WRAP)), (top, Some(OTHER))]);
        let made = apply(&mut s, &[content, top], "object.envelope.makeWithTopObject", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![made], vec![(made, WRAP)]));
        assert_ne!(lines(&s, t), plain);
        apply(&mut s, &[made], "object.envelope.release", &json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (2, vec![(content, WRAP)]));
    }

    /// A blend released with an opacity of its own leaves a group around its keys. The keys have the
    /// blend's text wrap, and the group has none.
    #[test]
    fn the_group_a_blend_leaves_has_no_text_wrap_beside_its_keys() {
        let (mut s, t, plain) = type_page();
        let keys = [ellipse(&mut s), square(&mut s)];
        wrap_each(&mut s, &keys.map(|id| (id, Some(WRAP))));
        let around = lines(&s, t);
        let made = apply(&mut s, &keys, "object.blend.make", &json!({"steps": 2})).unwrap();
        apply(&mut s, &[made], "transparency.set", &json!({"opacity": 50}));
        assert_ne!(lines(&s, t), plain);
        apply(&mut s, &[made], "object.blend.release", &json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (1, keys.map(|id| (id, WRAP)).to_vec()));
        assert_eq!(lines(&s, t), around);
    }

    /// Keys past the outline limit do not take the blend's text wrap on Release and keep their own. The
    /// group that a see-through blend leaves around them has none either.
    #[test]
    fn the_group_a_blend_leaves_around_large_keys_has_no_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Node, text::MAX_TAKEN_WRAP};

        for (anchors, takes) in [(100, true), (MAX_TAKEN_WRAP + 1, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let (small, large) = s
                .edit("Add", |d, sel| {
                    let mut small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                    small.extras_mut().wrap = Some(OTHER);
                    let large = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    let ids = (small.id.0, large.id.0);
                    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(small), Arc::new(large)], spec });
                    blend.extras_mut().wrap = Some(WRAP);
                    blend.opacity = 0.5;
                    let layer = d.default_layer();
                    sel.set([d.insert(layer, 0, blend)?]);
                    Ok(ids)
                })
                .unwrap();
            run(&mut s, "object.blend.release", json!({}));
            let group = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{anchors} anchors");
            let mut wraps = vec![];
            group.walk(&mut |n| wraps.extend(n.extras().wrap.map(|w| (n.id.0, w))));
            assert_eq!(wraps, if takes { vec![(small, WRAP), (large, WRAP)] } else { vec![(small, OTHER)] }, "{anchors} anchors");
        }
    }

    /// A blend that takes more keys keeps its own text wrap options. The keys of another blend it
    /// takes have that blend's options, and Release gives them all those of the blend.
    #[test]
    fn a_blend_that_takes_more_keys_keeps_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let keys = [ellipse(&mut s), square(&mut s)];
        let more = [square(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &keys.map(|id| (id, Some(WRAP))));
        wrap_each(&mut s, &more.map(|id| (id, Some(OTHER))));
        let first = apply(&mut s, &keys, "object.blend.make", &json!({"steps": 2})).unwrap();
        let second = apply(&mut s, &more, "object.blend.make", &json!({"steps": 2})).unwrap();
        assert_eq!(above_type(&s).1, [(first, WRAP), (second, OTHER)]);
        let made = apply(&mut s, &[first, second], "object.blend.make", &json!({})).unwrap();
        assert_eq!(above_type(&s).1, [(made, WRAP), (more[0], OTHER), (more[1], OTHER)]);
        apply(&mut s, &[made], "object.blend.release", &json!({}));
        assert_eq!(above_type(&s).1, [keys[0], keys[1], more[0], more[1]].map(|id| (id, WRAP)));
    }

    /// Merge Live Paint keeps the text wrap options of the group that takes the others. The paths of
    /// another group have the options that group had, and Release leaves them on those paths.
    #[test]
    fn the_paths_of_a_merged_live_paint_group_keep_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let paths = [ellipse(&mut s), square(&mut s)];
        let target = apply(&mut s, &paths[..1], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(paths[1], Some(WRAP))]);
        let joined = apply(&mut s, &paths[1..], "livePaint.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![target, joined], vec![(joined, WRAP)]));
        apply(&mut s, &[target, joined], "livePaint.merge", &json!({}));
        assert_eq!(above_type(&s), (vec![target], vec![(paths[1], WRAP)]));
        apply(&mut s, &[target], "livePaint.release", &json!({}));
        assert_eq!(above_type(&s).1, [(paths[1], WRAP)]);
    }

    /// A compound path of the paths of a wrapped group has the group's text wrap options, and Release
    /// All Containers gives them to its paths.
    #[test]
    fn the_paths_of_a_compound_path_take_its_text_wrap_from_release_all_containers() {
        let (mut s, t, plain) = type_page();
        let paths = [ellipse(&mut s), square(&mut s)];
        let group = apply(&mut s, &paths, "object.group", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        assert_ne!(lines(&s, t), plain);
        let compound = apply(&mut s, &[group], "object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![compound], vec![(compound, WRAP)]));
        apply(&mut s, &[compound], "addon.cleanup.releaseAll", &json!({"groups": false, "clipGroups": false}));
        assert_eq!(above_type(&s), (paths.to_vec(), paths.map(|id| (id, WRAP)).to_vec()));
        assert_ne!(lines(&s, t), plain);
    }

    /// A path past the outline limit, larger than the live object made of it, keeps its text wrap
    /// options inside, so Release gives them back. The live object has none.
    #[test]
    fn a_source_past_the_outline_limit_keeps_its_text_wrap_inside() {
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        // One unit of the outline is its subpath.
        for (anchors, taken) in [(MAX_TAKEN_WRAP - 1, true), (MAX_TAKEN_WRAP, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            ellipse(&mut s);
            let id = s
                .edit("Add", |d, _| {
                    let mut n = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    n.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok(d.insert(layer, 1, n)?)
                })
                .unwrap()
                .0;
            let made = apply(&mut s, &[id], "object.repeat.mirror", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![made], vec![(if taken { made } else { id }, WRAP)]), "{anchors} anchors");
            apply(&mut s, &[made], "object.repeat.release", &json!({}));
            assert_eq!(above_type(&s), (vec![id], vec![(id, WRAP)]), "{anchors} anchors: released");
        }
    }

    /// A rectangle beside [`square`].
    fn beside(s: &mut Session) -> u64 {
        run(s, "shape.rectangle", json!({"x": 200, "y": 110, "width": 60, "height": 60}))["id"].as_u64().unwrap()
    }

    /// Are these the same lines, to a hundredth of a point? Type measures the union of a group's
    /// members and each of several objects alone.
    fn near(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01)
    }

    /// The commands that take group `id` apart, with their params.
    fn release_commands(id: u64) -> [(&'static str, serde_json::Value); 5] {
        [
            ("object.ungroup", json!({"includeClipGroups": true})),
            ("addon.cleanup.deepUngroup", json!({"includeClipGroups": true})),
            ("addon.cleanup.releaseAll", json!({})),
            ("layer.releaseToLayers", json!({ "id": id })),
            ("layer.releaseToLayers", json!({"id": id, "build": true})),
        ]
    }

    /// Ungroup, Deep Ungroup, Release All Containers and Release to Layers give the text wrap options of
    /// a group to its members, also to one that has other options, and the lines of the type below stay
    /// where they were. Build gives them to each member in the lowest layer that holds it. A group
    /// without options leaves the members theirs. One undo restores the group and the lines.
    #[test]
    fn the_members_of_a_group_taken_apart_have_its_text_wrap() {
        for case in 0..release_commands(0).len() {
            for (first, wrap) in [(None, Some(WRAP)), (Some(OTHER), Some(WRAP)), (Some(OTHER), None), (None, None)] {
                let (mut s, t, plain) = type_page();
                let members = [square(&mut s), beside(&mut s)];
                wrap_each(&mut s, &[(members[0], first)]);
                let group = apply(&mut s, &members, "object.group", &json!({})).unwrap();
                wrap_each(&mut s, &[(group, wrap)]);
                let (command, p) = &release_commands(group)[case];
                let name = format!("{command} {p}, {first:?} in {wrap:?}");
                let before = (above_type(&s), lines(&s, t));
                assert_eq!(before.1 != plain, first.or(wrap).is_some(), "{name}: before");

                apply(&mut s, &[group], command, p);
                let (made, mut wraps) = above_type(&s);
                let mut expected = match wrap {
                    Some(w) => members.map(|id| (id, w)).to_vec(),
                    None => first.map(|w| (members[0], w)).into_iter().collect(),
                };
                if p.get("build").is_some() {
                    // The lowest layer holds a copy of the first member alone.
                    let copy = s.doc().unwrap().doc.node(NodeId(made[0])).unwrap().children().unwrap()[0].id.0;
                    assert!(!members.contains(&copy), "{name}");
                    match wrap {
                        Some(_) => expected[0].0 = copy,
                        None => wraps.retain(|(id, _)| *id != copy),
                    }
                }
                assert_eq!(wraps, expected, "{name}");
                assert!(s.doc().unwrap().doc.node(NodeId(group)).is_none(), "{name}: the group is left");
                assert!(near(&lines(&s, t), &before.1), "{name}: {:?} for {:?}", lines(&s, t), before.1);
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");
            }
        }
    }

    /// Type wraps around the clipping path of a clip group with text wrap options. When the group is
    /// taken apart, the clipping path alone has the options, and the art it clipped has none, not even
    /// those it had in the group, so the lines stay where they were.
    #[test]
    fn the_clipping_path_of_a_clip_group_taken_apart_has_its_text_wrap() {
        for case in 0..release_commands(0).len() {
            let (mut s, t, plain) = type_page();
            let art = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 40, "width": 300, "height": 200}))["id"].as_u64().unwrap();
            wrap_each(&mut s, &[(art, Some(OTHER))]);
            let path = square(&mut s);
            let clip = apply(&mut s, &[art, path], "object.clippingMask.make", &json!({})).unwrap();
            wrap_each(&mut s, &[(clip, Some(WRAP))]);
            let (command, p) = &release_commands(clip)[case];
            let before = (above_type(&s), lines(&s, t));
            assert_eq!(before.0, (vec![clip], vec![(clip, WRAP), (art, OTHER)]), "{command} {p}: before");
            assert_ne!(before.1, plain, "{command} {p}: before");

            apply(&mut s, &[clip], command, p);
            let (made, wraps) = above_type(&s);
            let lowest = if p.get("build").is_some() {
                // The lowest layer holds a copy of the clipping path alone.
                s.doc().unwrap().doc.node(NodeId(made[0])).unwrap().children().unwrap()[0].id.0
            } else {
                path
            };
            assert_eq!(wraps, [(lowest, WRAP)], "{command} {p}");
            assert!(near(&lines(&s, t), &before.1), "{command} {p}: {:?} for {:?}", lines(&s, t), before.1);
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{command} {p}: undone");
        }
    }

    /// A clip group with a hidden clipping path has no text wrap options to give, so the art it clipped
    /// keeps its own in the layers that Build makes, the top one included.
    #[test]
    fn build_leaves_clipped_art_its_text_wrap_when_the_clipping_path_is_hidden() {
        let (mut s, _, _) = type_page();
        let (art, above, path) = (beside(&mut s), ellipse(&mut s), square(&mut s));
        wrap_each(&mut s, &[(art, Some(OTHER))]);
        let clip = apply(&mut s, &[art, above, path], "object.clippingMask.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(clip, Some(WRAP))]);
        s.edit("Hide", |d, _| {
            d.node_mut(NodeId(path)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();

        run(&mut s, "layer.releaseToLayers", json!({"id": clip, "build": true}));
        let wraps: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
        assert_eq!((wrap_of(&s, art), wraps), (Some(OTHER), vec![OTHER; 2]));
    }

    /// Area type in a group with text wrap options does not wrap around the objects above it in the group.
    /// Release to Layers leaves the lines of the type, and of the copies that Build makes, as they were.
    #[test]
    fn area_type_released_to_layers_keeps_its_lines() {
        for clip in [false, true] {
            for build in [false, true] {
                let name = format!("clip {clip}, build {build}");
                let (mut s, _, _) = type_page();
                let inside = area_type(&mut s);
                let around = lines(&s, inside);
                let (middle, top) = (beside(&mut s), square(&mut s));
                let make = if clip { "object.clippingMask.make" } else { "object.group" };
                let group = apply(&mut s, &[inside, middle, top], make, &json!({})).unwrap();
                wrap_each(&mut s, &[(group, Some(WRAP))]);
                assert_eq!(lines(&s, inside), around, "{name}: before");

                run(&mut s, "layer.releaseToLayers", json!({"id": group, "build": build}));
                let mut type_ids = vec![];
                for n in s.doc().unwrap().doc.layers[0].children().unwrap().iter().skip(1) {
                    n.walk(&mut |c| type_ids.extend(matches!(c.kind, NodeKind::Text(_)).then_some(c.id.0)));
                }
                // The clipping path goes below the type, so the lowest layer holds it alone.
                assert_eq!(type_ids.len(), if !build { 1 } else { 3 - usize::from(clip) }, "{name}");
                for id in type_ids {
                    assert_eq!(lines(&s, id), around, "{name}: type {id}");
                }
            }
        }
    }

    /// Type at a point does not wrap, so of the copies that Build makes of it only the one in the lowest
    /// layer has the group's text wrap options.
    #[test]
    fn build_gives_point_type_the_text_wrap_of_its_group_once() {
        let (mut s, _, _) = type_page();
        let point = run(&mut s, "text.create", json!({"x": 140, "y": 200, "text": "HH", "size": 90}))["id"].as_u64().unwrap();
        let top = square(&mut s);
        let group = apply(&mut s, &[point, top], "object.group", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);

        run(&mut s, "layer.releaseToLayers", json!({"id": group, "build": true}));
        let mut wraps = vec![];
        for n in s.doc().unwrap().doc.layers[0].children().unwrap().iter().skip(1) {
            n.walk(&mut |c| wraps.extend(matches!(c.kind, NodeKind::Text(_)).then_some(c.extras().wrap)));
        }
        assert_eq!(wraps, [Some(WRAP), None]);
    }

    /// Deep Ungroup and Release All Containers on nested groups give each object the options of the
    /// outermost group that has some, which are the ones type uses. Ungroup gives them to the group inside.
    #[test]
    fn nested_groups_taken_apart_leave_the_outermost_text_wrap() {
        for outer in [Some(WRAP), None] {
            let (mut s, t, _) = type_page();
            let paths = [square(&mut s), beside(&mut s)];
            let last = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 250, "width": 60, "height": 60}))["id"].as_u64().unwrap();
            let inner = apply(&mut s, &paths, "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(inner, Some(OTHER))]);
            let group = apply(&mut s, &[inner, last], "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(group, outer)]);
            let around = lines(&s, t);

            let inside = outer.unwrap_or(OTHER);
            let rest = outer.map(|w| (last, w));
            apply(&mut s, &[group], "object.ungroup", &json!({}));
            assert_eq!(above_type(&s), (vec![inner, last], [(inner, inside)].into_iter().chain(rest).collect()), "{outer:?}: Ungroup");
            assert!(near(&lines(&s, t), &around), "{outer:?}: Ungroup");
            run(&mut s, "edit.undo", json!({}));

            for command in ["addon.cleanup.deepUngroup", "addon.cleanup.releaseAll"] {
                apply(&mut s, &[group], command, &json!({}));
                let all: Vec<_> = paths.map(|id| (id, inside)).into_iter().chain(rest).collect();
                assert_eq!(above_type(&s), (vec![paths[0], paths[1], last], all), "{outer:?}: {command}");
                assert!(near(&lines(&s, t), &around), "{outer:?}: {command}");
                run(&mut s, "edit.undo", json!({}));
            }
        }
    }

    /// Deep Ungroup leaves a clip group inside a group whole, with the outer group's text wrap options and
    /// its art as it was. With clip groups included, the clipping path has the options and the art none.
    #[test]
    fn deep_ungroup_gives_a_clip_group_inside_the_outer_text_wrap() {
        for clips in [false, true] {
            let (mut s, t, plain) = type_page();
            let art = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 40, "width": 300, "height": 200}))["id"].as_u64().unwrap();
            wrap_each(&mut s, &[(art, Some(OTHER))]);
            let path = square(&mut s);
            let clip = apply(&mut s, &[art, path], "object.clippingMask.make", &json!({})).unwrap();
            let last = beside(&mut s);
            let group = apply(&mut s, &[clip, last], "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            let around = lines(&s, t);
            assert_ne!(around, plain, "clips {clips}: before");

            apply(&mut s, &[group], "addon.cleanup.deepUngroup", &json!({ "includeClipGroups": clips }));
            let expected = if clips {
                (vec![art, path, last], vec![(path, WRAP), (last, WRAP)])
            } else {
                (vec![clip, last], vec![(clip, WRAP), (art, OTHER), (last, WRAP)])
            };
            assert_eq!(above_type(&s), expected, "clips {clips}");
            assert!(near(&lines(&s, t), &around), "clips {clips}: {:?} for {around:?}", lines(&s, t));
        }
    }

    /// Release Shaper Group gives the group's text wrap options to the original shapes, also to one that
    /// has others. Remove from Shaper Group gives them to the shape it takes out while the group keeps
    /// them, and so does the Layers panel for a shape without its own.
    #[test]
    fn the_shapes_of_a_shaper_group_take_its_text_wrap() {
        let (mut s, t, plain) = type_page();
        let shapes = [0, 50].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap());
        let scribble = json!({"ids": shapes, "points": [[65, 70], [85, 90], [65, 110], [85, 130]]});
        let group = run(&mut s, "shaper.scribble", scribble)["id"].as_u64().unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        run(&mut s, "layer.move", json!({"ids": [shapes[1]], "target": group, "place": "above"}));
        assert_eq!(above_type(&s), (vec![group, shapes[1]], vec![(group, WRAP), (shapes[1], WRAP)]), "the Layers panel");
        run(&mut s, "edit.undo", json!({}));

        wrap_each(&mut s, &[(shapes[1], Some(OTHER))]);
        let before = (above_type(&s), lines(&s, t));
        assert_eq!(before.0, (vec![group], vec![(group, WRAP), (shapes[1], OTHER)]));

        apply(&mut s, &[group], "shaper.release", &json!({}));
        assert_eq!(above_type(&s), (shapes.to_vec(), shapes.map(|id| (id, WRAP)).to_vec()));
        assert_ne!(lines(&s, t), plain);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((above_type(&s), lines(&s, t)), before, "undone");

        run(&mut s, "shaper.releaseSource", json!({"source": shapes[1]}));
        assert_eq!(above_type(&s), (vec![group, shapes[1]], vec![(group, WRAP), (shapes[1], WRAP)]));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((above_type(&s), lines(&s, t)), before, "undone");
    }

    /// A guide among artwork keeps its own text wrap options, or none, when the object that holds them is
    /// released and when the guide is moved out of it. The artwork takes the options of that object.
    #[test]
    fn a_guide_released_with_artwork_keeps_its_own_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{FillRule, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};

        for command in ["object.compoundPath.release", "object.intertwine.release", "object.ungroup", "layer.releaseToLayers", "node.move"] {
            for own in [None, Some(OTHER)] {
                let name = format!("{command}, the guide has {own:?}");
                let (mut s, _, _) = type_page();
                let (holder, square, guide) = s
                    .edit("Add", |d, _| {
                        let mut square =
                            |x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + 50.0, 150.0)), Appearance::default_art());
                        let (art, mut line) = (square(100.0), square(200.0));
                        line.extras_mut().wrap = own;
                        if let NodeKind::Path { guide, .. } = &mut line.kind {
                            *guide = true;
                        }
                        let (art_id, line_id) = (art.id.0, line.id.0);
                        let children = vec![Arc::new(line), Arc::new(art)];
                        let id = d.alloc_id();
                        let mut holder = match command {
                            "object.compoundPath.release" => Node::new(id, NodeKind::Compound { children, rule: FillRule::NonZero }),
                            "object.ungroup" | "layer.releaseToLayers" => Node::group(id, children),
                            _ => Node::new(id, NodeKind::Intertwine { children }),
                        };
                        holder.extras_mut().wrap = Some(WRAP);
                        let layer = d.default_layer();
                        Ok((d.insert(layer, 1, holder)?.0, art_id, line_id))
                    })
                    .unwrap();
                if command == "node.move" {
                    let layer = s.doc().unwrap().doc.layers[0].id.0;
                    run(&mut s, command, json!({"id": guide, "parent": layer}));
                } else {
                    // Build puts the guide in two layers, and the art in the top one alone.
                    let p = if command == "layer.releaseToLayers" { json!({"id": holder, "build": true}) } else { json!({}) };
                    apply(&mut s, &[holder], command, &p);
                    assert_eq!(wrap_of(&s, square), Some(WRAP), "{name}");
                }
                assert_eq!(wrap_of(&s, guide), own, "{name}");
            }
        }
    }

    /// Release to Layers (Build) gives the text wrap options of a group of guides to one copy of each guide.
    /// A guide moved out of a Live Paint group keeps its own, also when the faces and edges are hidden.
    #[test]
    fn guides_take_a_text_wrap_once_and_none_from_a_live_paint_group() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::live_paint::{FACE_NAME, LIVE_PAINT_NAME, SOURCES_NAME};
        use vectorcraft_doc::{Appearance, Document, Node};

        let square = |d: &mut Document, x: f64, as_guide: bool| {
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + 50.0, 150.0)), Appearance::default_art());
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = as_guide;
            }
            n
        };
        let wrapped = |d: &mut Document, children: Vec<Node>| {
            let mut group = Node::group(d.alloc_id(), children.into_iter().map(Arc::new).collect());
            group.extras_mut().wrap = Some(WRAP);
            group
        };

        let (mut s, _, _) = type_page();
        let (group, guides) = s
            .edit("Add", |d, _| {
                let children = vec![square(d, 100.0, true), square(d, 200.0, true)];
                let ids: Vec<u64> = children.iter().map(|c| c.id.0).collect();
                let group = wrapped(d, children);
                let layer = d.default_layer();
                Ok((d.insert(layer, 1, group)?.0, ids))
            })
            .unwrap();
        run(&mut s, "layer.releaseToLayers", json!({"id": group, "build": true}));
        // The top layer has both guides, and the layer below it a copy of the first.
        assert_eq!([wrap_of(&s, guides[0]), wrap_of(&s, guides[1])], [None, Some(WRAP)]);
        let mut wraps = 0;
        s.doc().unwrap().doc.walk(|n| wraps += usize::from(n.extras().wrap.is_some()));
        assert_eq!(wraps, 2);

        for own in [None, Some(OTHER)] {
            let (mut s, _, _) = type_page();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let path = square(d, 100.0, false);
            let mut sources = Node::group(d.alloc_id(), vec![Arc::new(path)]);
            sources.name = Some(SOURCES_NAME.into());
            let mut face = square(d, 100.0, false);
            face.name = Some(FACE_NAME.into());
            (sources.visible, face.visible) = (false, false);
            let mut guide = square(d, 200.0, true);
            guide.extras_mut().wrap = own;
            let id = guide.id;
            let mut paint = wrapped(d, vec![sources, face, guide]);
            paint.name = Some(LIVE_PAINT_NAME.into());
            let layer = d.default_layer();
            d.insert(layer, 1, paint).unwrap();
            let layer = d.layers[0].id.0;
            run(&mut s, "node.move", json!({"id": id.0, "parent": layer}));
            assert_eq!(wrap_of(&s, id.0), own);
        }
    }

    /// Release to Layers on a group in an Intertwine group takes the members out of both, with the text
    /// wrap options of the Intertwine group.
    #[test]
    fn a_group_released_to_layers_from_a_live_object_takes_its_text_wrap() {
        let (mut s, t, plain) = type_page();
        let members = [square(&mut s), beside(&mut s)];
        let group = apply(&mut s, &members, "object.group", &json!({})).unwrap();
        let others = [ellipse(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &[group, others[0], others[1]].map(|id| (id, Some(WRAP))));
        let live = apply(&mut s, &[group, others[0], others[1]], "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![live], vec![(live, WRAP)]));
        run(&mut s, "layer.releaseToLayers", json!({ "id": group }));
        assert_eq!(members.map(|id| wrap_of(&s, id)), [Some(WRAP); 2]);
        run(&mut s, "object.textWrap.release", json!({"ids": [live]}));
        assert_ne!(lines(&s, t), plain);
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
