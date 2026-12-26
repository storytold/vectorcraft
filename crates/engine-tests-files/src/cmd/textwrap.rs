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

    /// The result of a Pathfinder command, an expanded compound shape and a new symbol's instance
    /// have the text wrap options that all the objects they are made of have, also when these are the
    /// members of one group, and none when the options differ or one object has none.
    #[test]
    fn a_combined_object_takes_the_text_wrap_that_all_its_sources_have() {
        let commands = ["object.pathfinder.unite", "object.pathfinder.divide", "object.compoundShape.expand", "symbol.new"];
        for command in commands {
            for pair in [[Some(WRAP), Some(WRAP)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, None]] {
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

                    apply(&mut s, &sources, command, &json!({}));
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
            run(&mut s, "layer.move", json!({"ids": [out], "target": group, "place": "above"}));
            assert_eq!((wrap_of(&s, member), wrap_of(&s, out)), (None, Some(WRAP)), "opacity {opacity}");
            let left = s.doc().unwrap().doc.node(NodeId(group)).map(|n| n.extras().wrap);
            assert_eq!(left, (opacity < 1.0).then_some(None), "opacity {opacity}: a group with an opacity stays");
        }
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
