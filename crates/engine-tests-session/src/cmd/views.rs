mod tests {
    use serde_json::json;

    use crate::Session;

    include!("../../../engine/src/tests/support/cmd/views/tests.rs");

    /// Malformed dimensions are rejected rather than saving an arbitrary or partial viewport.
    #[test]
    fn saved_views_require_exact_finite_coordinates_and_rotation() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let before = s.doc().unwrap().history.undo.len();
        for params in [
            json!({"center": [10], "zoom": 2}),
            json!({"center": [10, 20, 30], "zoom": 2}),
            json!({"center": [10, "bad"], "zoom": 2}),
            json!({"center": [10, 20], "zoom": 2, "rotation": "bad"}),
            json!({"center": [10, 20], "zoom": 2, "rotation": null}),
        ] {
            assert!(s.execute("view.saved.new", &params).is_err(), "accepted {params}");
            assert!(s.doc().unwrap().doc.views.is_empty());
            assert_eq!(s.doc().unwrap().history.undo.len(), before);
        }
        s.execute("view.saved.new", &json!({"center": [10, 20], "zoom": 2, "rotation": -15})).unwrap();
        let views = &s.doc().unwrap().doc.views;
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].rotation, -15.0);
    }

    #[test]
    fn save_rename_delete_views() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let v = s.execute("view.saved.new", &json!({"center": [100, 200], "zoom": 2.0})).unwrap();
        assert_eq!(v["name"], json!("View 1"));
        s.execute("view.saved.new", &json!({"name": "Logo", "center": [10, 20], "zoom": 4.0, "rotation": 15})).unwrap();
        assert!(s.execute("view.saved.new", &json!({"name": "Logo", "center": [0, 0], "zoom": 1.0})).is_err());
        assert!(s.execute("view.saved.new", &json!({"center": [0, 0], "zoom": 0})).is_err());
        s.execute("view.saved.edit", &json!({"name": "View 1", "newName": "Overview"})).unwrap();
        let l = s.execute("view.saved.list", &json!({})).unwrap();
        assert_eq!(l["views"][0]["name"], json!("Overview"));
        assert_eq!(l["views"][1]["rotation"], json!(15.0));
        s.execute("view.saved.edit", &json!({"name": "Logo", "delete": true})).unwrap();
        assert_eq!(s.doc().unwrap().doc.views.len(), 1);
        // Views travel with the file.
        let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
        assert_eq!(vectorcraft_format::load(&bytes).unwrap().views[0].name, "Overview");
    }

    fn names(s: &mut Session) -> Vec<String> {
        s.doc().unwrap().doc.views.iter().map(|v| v.name.clone()).collect()
    }

    /// Two named views go out with the file and come back with their names, centres, zooms and
    /// rotations, in order.
    #[test]
    fn saved_views_reopen_with_their_names_and_viewports() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("view.saved.new", &json!({"name": "Overview", "center": [306, 396], "zoom": 0.5})).unwrap();
        s.execute("view.saved.new", &json!({"name": "Logo detail", "center": [40.25, -12.5], "zoom": 8, "rotation": -30})).unwrap();
        let saved = s.doc().unwrap().doc.views.clone();
        let back = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
        assert_eq!(back.views, saved);
        assert_eq!((back.views[1].center.x, back.views[1].center.y, back.views[1].zoom, back.views[1].rotation), (40.25, -12.5, 8.0, -30.0));
    }

    /// Edit Views… applies its renames and deletes together, as one undo step, by the names the
    /// views had before (so two can swap names); a shared or unknown name changes nothing.
    #[test]
    fn edit_views_applies_several_edits_as_one_step() {
        let mut s = session_with_views(&["A", "B", "C"]);
        let steps = s.doc().unwrap().history.undo.len();
        let edits = json!({"edits": [
            {"name": "A", "newName": "B"},
            {"name": "B", "newName": " A "},
            {"name": "C", "delete": true},
        ]});
        let r = s.execute("view.saved.edit", &edits).unwrap();
        assert_eq!(r["views"].as_array().map(Vec::len), Some(2));
        assert_eq!(names(&mut s), ["B", "A"]);
        // The views keep their viewports under their new names.
        assert_eq!(s.doc().unwrap().doc.views[0].zoom, 1.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(names(&mut s), ["A", "B", "C"]);
        for bad in [
            json!({"edits": [{"name": "A", "newName": "C"}]}),
            json!({"edits": [{"name": "A", "newName": "X"}, {"name": "B", "newName": "X"}]}),
            json!({"edits": [{"name": "A", "delete": true}, {"name": "Nope", "delete": true}]}),
            json!({"edits": [{"name": "A", "newName": "  "}]}),
        ] {
            assert!(s.execute("view.saved.edit", &bad).is_err(), "accepted {bad}");
            assert_eq!(names(&mut s), ["A", "B", "C"]);
        }
    }

    /// A document keeps at most 25 views; unnamed ones take the first free "View N", and names are
    /// capped like other names the user gives.
    #[test]
    fn a_document_keeps_at_most_25_views() {
        let all: Vec<String> = (0..25).map(|i| format!("V{i}")).collect();
        let mut s = session_with_views(&all.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(s.execute("view.saved.new", &json!({"name": "One too many", "center": [0, 0], "zoom": 1})).is_err());
        assert_eq!(s.doc().unwrap().doc.views.len(), 25);
        s.execute("view.saved.edit", &json!({"name": "V0", "delete": true})).unwrap();
        assert_eq!(s.execute("view.saved.new", &json!({"center": [0, 0], "zoom": 1})).unwrap()["name"], "View 1");
        s.execute("view.saved.edit", &json!({"name": "V1", "delete": true})).unwrap();
        let long = "x".repeat(1000);
        assert_eq!(s.execute("view.saved.new", &json!({"name": long, "center": [0, 0], "zoom": 1})).unwrap()["name"], "x".repeat(255));
    }

    /// Each command refuses a value its schema doesn't take with an error naming the parameter, and
    /// leaves the document, its views, its undo history and the settings as they were.
    #[test]
    fn each_view_command_refuses_a_bad_value_naming_the_parameter() {
        let mut s = session_with_views(&["A"]);
        for (id, params, named) in [
            ("view.capsLock", json!({"on": "yes"}), "`on`"),
            ("view.capsLock", json!({"of": true}), "`of`"),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 0}), "`zoom`"),
            ("view.saved.new", json!({"center": [0, "0"], "zoom": 1}), "`center`"),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 1, "rotation": "15"}), "`rotation`"),
            ("view.saved.new", json!({"name": 5, "center": [0, 0], "zoom": 1}), "`name`"),
            ("view.saved.new", json!({"zoom": 1}), "`center`"),
            ("view.saved.edit", json!({"name": "A", "delete": "yes"}), "`delete`"),
            ("view.saved.edit", json!({"name": "A", "newName": 7}), "`newName`"),
            ("view.saved.edit", json!({"edits": [{"name": "A", "delete": 1}]}), "`edits[0].delete`"),
            ("view.saved.edit", json!({"edits": [{"newName": "B"}]}), "`edits[0].name`"),
            ("view.saved.edit", json!({"edits": "A"}), "`edits`"),
            ("view.saved.list", json!({"all": true}), "`all`"),
            ("view.transparencyGrid", json!({"on": 1}), "`on`"),
            ("view.snapToGlyph.options", json!({"bounds": "off"}), "`bounds`"),
            ("view.snapToPixel.options", json!({"moving": "off"}), "`moving`"),
            ("view.snapToPixel.options", json!({"drawing": false, "rotating": false}), "`rotating`"),
        ] {
            let st = s.doc().unwrap();
            let doc = (st.doc.views.clone(), st.history.undo.len(), st.is_dirty());
            let grid_state = |st: &vectorcraft_engine::DocState| [false, true].map(|default| st.transparency_grid_enabled(default));
            let (grid, caps, snap, pixel) = (grid_state(st), s.caps_lock, s.prefs.glyph_snap, s.prefs.pixel_snap);
            let e = s.execute(id, &params).unwrap_err().to_string();
            assert!(e.contains(id) && e.contains(named), "{id} {params}: {e}");
            let st = s.doc().unwrap();
            assert_eq!((&st.doc.views, st.history.undo.len(), st.is_dirty()), (&doc.0, doc.1, doc.2), "{id} {params}");
            assert_eq!((grid_state(st), s.caps_lock, s.prefs.glyph_snap, s.prefs.pixel_snap), (grid, caps, snap, pixel), "{id} {params}");
        }
    }

    /// An edit list with nothing in it and an edit that leaves a view as it is add no undo step;
    /// names with path characters are only names; a key with one is refused and named.
    #[test]
    fn edit_views_edges() {
        let mut s = session_with_views(&["a.b[0]", "plain"]);
        let steps = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("view.saved.edit", &json!({"edits": []})).unwrap()["views"].as_array().map(Vec::len), Some(2));
        s.execute("view.saved.edit", &json!({"name": "plain", "newName": "plain"})).unwrap();
        s.execute("view.saved.edit", &json!({"edits": [{"name": "plain", "newName": "plain"}]})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        s.execute("view.saved.edit", &json!({"name": "a.b[0]", "newName": "c[1].d"})).unwrap();
        assert_eq!(names(&mut s), ["c[1].d", "plain"]);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        let e = s.execute("view.saved.edit", &json!({"a.b": 1})).unwrap_err().to_string();
        assert!(e.contains("`a.b`"), "{e}");
        let e = s.execute("view.saved.edit", &json!({"edits": [{"name": "plain", "a.b": 1}]})).unwrap_err().to_string();
        assert!(e.contains("`edits[0].a.b`; it takes: name, newName, delete"), "{e}");
        // Repeated and unknown names keep the command's own errors.
        let e = s.execute("view.saved.edit", &json!({"edits": [{"name": "plain", "newName": "c[1].d"}]})).unwrap_err().to_string();
        assert!(e.contains("exists"), "{e}");
        let e = s.execute("view.saved.edit", &json!({"name": "", "delete": true})).unwrap_err().to_string();
        assert!(e.contains("no view named"), "{e}");
    }

    /// A refused call during a drag leaves the drag running and adds no undo step; canceling the
    /// drag then leaves the history as it was.
    #[test]
    fn a_refused_call_leaves_an_interaction_alone() {
        let mut s = session_with_views(&["A"]);
        let steps = s.doc().unwrap().history.undo.len();
        s.begin_interaction("Move").unwrap();
        assert!(s.execute("view.saved.new", &json!({"name": 5, "center": [0, 0], "zoom": 1})).is_err());
        assert!(s.doc().unwrap().interaction.is_some());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        s.cancel_interaction().unwrap();
        assert!(s.doc().unwrap().interaction.is_none());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        assert_eq!(names(&mut s), ["A"]);
    }

    /// Edit Views… is off until the document has a view.
    #[test]
    fn edit_views_needs_a_saved_view() {
        let mut s = session_with_views(&[]);
        assert!(s.execute("view.saved.edit", &json!({})).is_err());
        s.execute("view.saved.new", &json!({"name": "Only", "center": [0, 0], "zoom": 1})).unwrap();
        assert_eq!(s.execute("view.saved.edit", &json!({})).unwrap()["views"][0]["name"], "Only");
    }
}
