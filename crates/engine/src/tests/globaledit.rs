//! Select › Start Global Edit (`select.globalEdit`, `select.globalEditOptions`): which objects
//! count as similar, and edits made to one of them reaching the others in proportion, as one undo
//! step. Behaviour: <https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-similar-objects.html>.

use serde_json::{Value, json};
use vectorcraft_doc::Node;

use crate::*;

include!("support/globaledit.rs");

#[test]
fn after_an_edit_only_the_changed_objects_are_compared_again_from_scratch() {
    use crate::cmd::globaledit::{FORMS_MADE, OUTLINES_MADE, highlights};
    let made = || (FORMS_MADE.with(std::cell::Cell::get), OUTLINES_MADE.with(std::cell::Cell::get));
    let since = |b: (usize, usize)| {
        let n = made();
        (n.0 - b.0, n.1 - b.1)
    };
    let mut s = session();
    let key = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let copies: Vec<NodeId> = (1..40).map(|i| rect(&mut s, 20.0 * f64::from(i % 20), 100.0 + 20.0 * f64::from(i / 20), 10.0, 10.0)).collect();
    sel(&mut s, &[key]);
    let before = made();
    assert_eq!(highlights(&s).len(), 39);
    assert_eq!(since(before), (40, 39), "the first preview measures each object");
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let before = made();
    assert_eq!(highlights(&s).len(), 39);
    assert_eq!(since(before), (2, 0), "the selected object before and after the move only: the copies are unchanged");
    sel(&mut s, &[copies[0]]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    sel(&mut s, &[copies[1]]);
    s.execute("object.move", &json!({"dx": 300, "dy": 0})).unwrap();
    sel(&mut s, &[copies[2]]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    sel(&mut s, &[key]);
    let before = made();
    let shown = highlights(&s);
    assert_eq!(since(before), (4, 2), "the selected object and the three edited copies, two of them still similar");
    assert_eq!(shown.len(), 38, "the widened copy is another shape; the moved and the enlarged ones still match");
    let moved = node(&s, copies[1]).stroke_path().unwrap();
    assert!(shown.groups.iter().flat_map(|(_, paths)| paths.iter()).any(|p| *p == moved), "the moved copy is shown where it is now");
    s.execute("select.globalEditOptions", &json!({"size": true})).unwrap();
    assert_eq!(highlights(&s).len(), 37, "with Size, the enlarged copy is left out");
    assert_eq!(crate::cmd::globaledit::match_count(&s), 38);
}

#[test]
fn an_edit_to_the_selected_object_alone_keeps_the_similar_objects_without_a_walk() {
    use crate::cmd::globaledit::{OBJECTS_WALKED, highlights};
    let walked = || OBJECTS_WALKED.with(std::cell::Cell::get);
    // The outlines `highlights` gives, and how many objects it looked at for them.
    let shown = |s: &Session| {
        let before = walked();
        let out = highlights(s);
        (out, walked() - before)
    };
    // The outlines in each layer color.
    let paths = |h: &crate::cmd::globaledit::Highlights| h.groups.iter().map(|(c, p)| (*c, p.to_vec())).collect::<Vec<_>>();
    // The outlines a walk finds, the options set again so that nothing is kept.
    let fresh = |s: &mut Session| {
        let size = s.global_edit_options.size;
        s.execute("select.globalEditOptions", &json!({"size": !size})).unwrap();
        highlights(s);
        s.execute("select.globalEditOptions", &json!({"size": size})).unwrap();
        let before = walked();
        let out = highlights(s);
        assert!(walked() > before, "a walk");
        paths(&out)
    };
    let mut s = session();
    let key = rect(&mut s, 0.37, 0.91, 10.3, 10.3);
    let copies: Vec<NodeId> = (1..40).map(|i| rect(&mut s, 20.0 * f64::from(i % 20), 100.0 + 20.0 * f64::from(i / 20), 10.3, 10.3)).collect();
    sel(&mut s, &[key]);
    let (first, n) = shown(&s);
    assert_eq!(first.len(), 39);
    assert!(n >= 40, "the first preview walks every object");

    // The move rounds the form in its unit box differently; the same objects are like it.
    s.execute("object.move", &json!({"dx": 3.17, "dy": 1.29})).unwrap();
    let (out, n) = shown(&s);
    assert_eq!(n, 0, "a move of the selected object alone compares the others as before");
    assert!(std::sync::Arc::ptr_eq(&out, &first), "the canvas keeps the outlines it stroked");
    assert_eq!(paths(&out), fresh(&mut s));

    // Another object moved: it is shown where it is now.
    sel(&mut s, &[copies[0]]);
    s.execute("object.move", &json!({"dx": 300, "dy": 0})).unwrap();
    sel(&mut s, &[key]);
    let (out, n) = shown(&s);
    assert!(n > 0, "another object changed");
    let moved = node(&s, copies[0]).stroke_path().unwrap();
    assert!(out.groups.iter().flat_map(|(_, p)| p.iter()).any(|p| *p == moved), "the moved copy is shown where it is now");
    assert_eq!(paths(&out), fresh(&mut s));

    // The selected object took another shape: none of the squares is like it.
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let (out, n) = shown(&s);
    assert!(n > 0 && out.is_empty(), "the widened square matches none of the squares");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shown(&s).0.len(), 39);

    // With Size, a larger copy of the selected square is another size.
    s.execute("select.globalEditOptions", &json!({"size": true})).unwrap();
    assert_eq!(shown(&s).0.len(), 39);
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let (out, n) = shown(&s);
    assert!(n > 0 && out.is_empty(), "the enlarged square has the size of none of them");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.globalEditOptions", &json!({"size": false})).unwrap();

    // With Appearance, another fill on the selected square leaves the others out.
    s.execute("select.globalEditOptions", &json!({"appearance": true})).unwrap();
    assert_eq!(shown(&s).0.len(), 39);
    s.execute("paint.setFill", &json!({"color": "#12ab34"})).unwrap();
    let (out, n) = shown(&s);
    assert!(n > 0 && out.is_empty(), "the others have another fill now");
    s.execute("select.globalEditOptions", &json!({"appearance": false})).unwrap();

    // Reflected, the selected kite keeps its size but is no longer like its copy.
    let lone = kite(&mut s, 0.0, 500.0, 1.0);
    kite(&mut s, 200.0, 500.0, 1.0);
    sel(&mut s, &[lone]);
    assert_eq!(shown(&s).0.len(), 1);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let (out, n) = shown(&s);
    assert!(n > 0 && out.is_empty(), "a reflected copy is not like it");
}

#[test]
fn a_group_selected_inside_a_group_keeps_its_similar_objects_after_a_move() {
    use crate::cmd::globaledit::{OBJECTS_WALKED, highlights};
    let walked = || OBJECTS_WALKED.with(std::cell::Cell::get);
    let mut s = session();
    let group = |s: &mut Session, ids: &[NodeId]| {
        sel(s, ids);
        NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap())
    };
    // A group of two squares inside an outer group with a third square, and a copy of both: the
    // copy's inner group is like the selected inner group.
    let a = [rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0)];
    let inner = group(&mut s, &a);
    let third = rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    let outer = group(&mut s, &[inner, third]);
    let b = [rect(&mut s, 0.0, 100.0, 10.0, 10.0), rect(&mut s, 20.0, 100.0, 10.0, 10.0)];
    let inner_copy = group(&mut s, &b);
    let third_copy = rect(&mut s, 40.0, 100.0, 10.0, 10.0);
    group(&mut s, &[inner_copy, third_copy]);
    sel(&mut s, &[inner]);
    let first = highlights(&s);
    assert_eq!(crate::cmd::globaledit::match_count(&s), 2, "the copy's inner group; the outer group {outer} holds the selected one");
    assert!(!first.is_empty());
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let before = walked();
    assert!(std::sync::Arc::ptr_eq(&highlights(&s), &first));
    assert_eq!(walked(), before, "the outer group changed with the selected group only");
    s.execute("select.globalEditOptions", &json!({"size": true})).unwrap();
    s.execute("select.globalEditOptions", &json!({"size": false})).unwrap();
    assert_eq!(highlights(&s).groups, first.groups, "a walk finds the same");
    assert!(walked() > before);
}

/// Selection & Anchor Display › Highlight Similar Objects off: selecting one object outlines nothing else until Global
/// Edit starts, which still outlines its members; on again, the objects a start would take are outlined again.
#[test]
fn highlight_similar_objects_off_outlines_the_matches_only_while_global_edit_is_on() {
    let mut s = session();
    let [a, b, ..] = squares(&mut s);
    let outline = node(&s, b).stroke_path().unwrap();
    let shown = |s: &mut Session| {
        s.overlays(ViewInfo::default()).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Outlines { paths, .. } if paths.contains(&outline)))
    };
    s.select_tool("selection", ViewInfo::default()).unwrap();
    sel(&mut s, &[a]);
    assert!(shown(&mut s), "on by default");
    let kept = |s: &Session| s.active().is_some_and(|d| d.similar_outlines.borrow().is_some());
    assert!(kept(&s), "on: the outlines are kept for the next frame");
    s.execute("prefs.set", &json!({"key": "highlightSimilarObjects", "value": false})).unwrap();
    assert!(!shown(&mut s), "off: the copy is not outlined while the square is selected");
    assert!(!kept(&s), "off: the kept outlines and their document are dropped");
    assert!(crate::cmd::globaledit::highlights(&s).is_empty());
    let r = s.execute("select.globalEditOptions", &json!({})).unwrap();
    assert_eq!(r["count"], 3, "Global Edit still finds the square, its copy and the smaller square: {r}");
    s.execute("select.globalEdit", &json!({})).unwrap();
    assert!(shown(&mut s), "the members are outlined while Global Edit is on");
    s.execute("select.globalEdit", &json!({})).unwrap();
    assert!(!shown(&mut s), "stopped, nothing is outlined again");
    s.execute("prefs.set", &json!({"key": "highlightSimilarObjects", "value": true})).unwrap();
    assert!(shown(&mut s), "on again, the copy is outlined");
}

/// Turning Highlight Similar Objects off drops the outlines and forms kept for them in every open document, with another
/// tool active too; the next count of the matches makes the forms again, and the frames and counts after it keep them.
#[test]
fn highlight_similar_objects_off_drops_what_every_open_document_kept() {
    use crate::cmd::globaledit::FORMS_MADE;
    let mut s = session();
    let [a, ..] = squares(&mut s);
    s.select_tool("selection", ViewInfo::default()).unwrap();
    sel(&mut s, &[a]);
    s.overlays(ViewInfo::default());
    let count = |s: &mut Session| {
        let before = FORMS_MADE.with(std::cell::Cell::get);
        s.execute("select.globalEditOptions", &json!({})).unwrap();
        FORMS_MADE.with(std::cell::Cell::get) - before
    };
    let kept = count(&mut s);
    s.execute("file.new", &json!({})).unwrap();
    s.select_tool("pen", ViewInfo::default()).unwrap();
    assert!(s.docs[0].similar_outlines.borrow().is_some(), "on: the first document keeps its outlines in the background");
    s.execute("prefs.set", &json!({"key": "highlightSimilarObjects", "value": false})).unwrap();
    assert!(s.docs[0].similar_outlines.borrow().is_none(), "off: they are dropped, though it is not the active document");
    s.set_active(0);
    assert!(count(&mut s) > kept, "off: the forms were dropped too, so the count makes them again");
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.overlays(ViewInfo::default());
    assert_eq!(count(&mut s), kept, "off: a later frame keeps the count's forms");
}

/// A failed batch puts back Highlight Similar Objects, the document and its cached outlines, so the
/// next frame outlines the matches again. With the preference off, a frame clears a cache that is
/// still there, even when it draws the active Global Edit instead.
#[test]
fn a_failed_batch_puts_highlight_similar_objects_and_the_cached_outlines_back() {
    use crate::cmd::globaledit::highlights;

    for global_edit in [false, true] {
        let mut s = session();
        let [a, b, ..] = squares(&mut s);
        s.select_tool("selection", ViewInfo::default()).unwrap();
        sel(&mut s, &[a]);
        assert!(!highlights(&s).is_empty());
        if global_edit {
            start(&mut s, a, json!({}));
            s.select_tool("pen", ViewInfo::default()).unwrap();
            assert!(!highlights(&s).is_empty());
            assert!(s.docs[0].similar_outlines.borrow().is_some(), "on: Global Edit leaves the preview cached");
        }

        let err = s
            .execute(
                "command.batch",
                &json!({"commands": [
                    {"command": "prefs.set", "params": {"key": "highlightSimilarObjects", "value": false}},
                    {"command": "prefs.set", "params": {"key": "highlightSimilarObjects", "value": "invalid"}}
                ]}),
            )
            .unwrap_err();
        assert!(err.to_string().contains("batch step 1"), "the second step fails: {err}");
        assert!(s.prefs.highlight_similar_objects, "the failed batch puts the preference back");
        assert!(s.docs[0].similar_outlines.borrow().is_some(), "rollback put the preview cache back");
        assert_eq!(s.docs[0].global_edit.is_some(), global_edit);

        let outline = node(&s, b).stroke_path().unwrap();
        let shown = |s: &mut Session| {
            s.overlays(ViewInfo::default())
                .iter()
                .any(|overlay| matches!(overlay, vectorcraft_tools::Overlay::Outlines { paths, .. } if paths.contains(&outline)))
        };
        assert!(shown(&mut s), "the frame outlines the match again");
        assert!(s.docs[0].similar_outlines.borrow().is_some(), "on: the preview cache stays");

        // Set without the command, which clears the cache itself.
        s.prefs.highlight_similar_objects = false;
        assert_eq!(shown(&mut s), global_edit, "the frame shows only active Global Edit outlines");
        assert!(s.docs[0].similar_outlines.borrow().is_none(), "the frame drops the restored preview cache with Global Edit active: {global_edit}");
    }
}

/// With Highlight Similar Objects off before anything was looked up, a selection does not walk the document for the
/// outlines; turned on, the same selection walks it and outlines the matches.
#[test]
fn highlight_similar_objects_off_skips_the_walk() {
    use crate::cmd::globaledit::OBJECTS_WALKED;
    let walked = || OBJECTS_WALKED.with(std::cell::Cell::get);
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "highlightSimilarObjects", "value": false})).unwrap();
    let [a, b, ..] = squares(&mut s);
    let outline = node(&s, b).stroke_path().unwrap();
    let shown = |s: &mut Session| {
        s.overlays(ViewInfo::default()).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Outlines { paths, .. } if paths.contains(&outline)))
    };
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let before = walked();
    sel(&mut s, &[a]);
    assert!(!shown(&mut s), "off: the copy is not outlined");
    assert_eq!(walked(), before, "off: no object is looked at");
    s.execute("prefs.set", &json!({"key": "highlightSimilarObjects", "value": true})).unwrap();
    assert!(shown(&mut s), "on: the copy is outlined");
    assert!(walked() > before, "on: the document is walked");
}
