//! The length of the selected paths ([`Session::selection_path_length`]) and `object.setLength`,
//! which scales the selection to a length.

use serde_json::{Value, json};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::cmd::select::OBJECTS_WALKS;
use crate::cmd::{lengths_measured, path_metrics_measured};
use crate::*;

include!("support/pathlength.rs");

/// The paths are measured once for a document version and selection, and again after either changes.
#[test]
fn the_length_is_measured_once_for_each_document_and_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 20.0, 20.0));
    let before = lengths_measured();
    for _ in 0..5 {
        assert_length(&s, 80.0, "the second rectangle");
    }
    assert_eq!(lengths_measured() - before, 1);
    select(&mut s, &[a, b]);
    assert_length(&s, 120.0, "both");
    s.select(|_, sel| {
        sel.anchors.insert(a, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    for _ in 0..2 {
        assert!(s.selection_path_length().is_err(), "an anchor of the first");
    }
    assert_eq!(lengths_measured() - before, 3, "a new selection and picked anchors are each measured once");
    select(&mut s, &[b]);
    assert_length(&s, 80.0, "before an edit");
    let before = lengths_measured();
    s.execute("object.scale", &json!({"sx": 50})).unwrap();
    assert_length(&s, 40.0, "after an edit");
    assert_eq!(lengths_measured() - before, 1);
    // A segment stays picked only while its path has picked anchors, so every anchor is picked first.
    s.select(|_, sel| {
        sel.anchors.insert(b, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    assert_length(&s, 40.0, "every anchor picked");
    assert_eq!(lengths_measured() - before, 2);
    s.select(|_, sel| {
        sel.segments.insert(b, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    let refused = s.selection_path_length();
    assert!(refused.as_ref().is_err_and(|why| why.contains("only some points")), "{refused:?}");
    assert_eq!(lengths_measured() - before, 3, "a picked segment alone is a new selection");
    assert_eq!(s.selection_path_length(), refused);
    assert_eq!(lengths_measured() - before, 3, "the refusal is kept");
}

/// The metrics of the selected paths are what `document.info` gives for them, and they are measured once for a document
/// version and selection.
#[test]
fn the_path_metrics_match_document_info_and_are_measured_once() {
    let mut s = session();
    assert_eq!(Session::new().selection_path_metrics(), None);
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 2.0, 2.0, 6.0, 6.0));
    let line = id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": 30, "y2": 50})).unwrap());
    let other = rect(&mut s, 50.0, 0.0, 5.0, 5.0);
    select(&mut s, &[a, b]);
    let ring = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[other, line]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    // (the selection, its paths, their length, their area): a member selected with its group or compound path counts once.
    for (ids, paths, length, area) in [
        (vec![], 0, 0.0, 0.0),
        (vec![line], 1, 30.0, 0.0),
        (vec![ring, a], 3, 64.0, 64.0),
        (vec![a], 1, 40.0, 100.0),
        (vec![ring, group, other], 5, 114.0, 89.0),
    ] {
        select(&mut s, &ids);
        let (before, _) = path_metrics_measured();
        let got = s.selection_path_metrics().unwrap();
        assert_eq!(s.selection_path_metrics(), Some(got));
        assert_eq!(path_metrics_measured().0 - before, 1, "{ids:?}");
        assert_eq!((got.paths, got.unmeasured), (paths, 0), "{ids:?}");
        assert!((got.length - length).abs() < 1e-6 && (got.area - area).abs() < 1e-6, "{ids:?}: {got:?}");
        let info = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert_eq!((info["pathLength"].as_f64(), info["pathArea"].as_f64()), (Some(got.length), Some(got.area)), "{ids:?}");
    }
    select(&mut s, &[other]);
    assert_eq!(s.selection_path_metrics().map(|m| m.area), Some(25.0));
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let scaled = s.selection_path_metrics().unwrap();
    assert!((scaled.area - 100.0).abs() < 1e-6, "an edit is measured again: {scaled:?}");
}

/// After an edit, only the areas of the shapes it changed are measured again: none for a move, and one when one of
/// several selected paths changes.
#[test]
fn an_edit_measures_only_the_areas_it_changes() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0, 10.0, 10.0, 10.0), rect(&mut s, 40.0, 10.0, 20.0, 20.0));
    select(&mut s, &[a, b]);
    // (the command, its params, the areas measured after it, the total area)
    for (command, params, measured, area) in [
        ("object.move", json!({"dx": 33.3, "dy": -7.1}), 0, 500.0),
        ("object.scale", json!({"ids": [b.0], "sx": 200, "sy": 100}), 1, 900.0),
        ("object.scale", json!({"sx": 50, "sy": 50}), 2, 225.0),
    ] {
        s.selection_path_metrics().unwrap();
        s.execute(command, &params).unwrap();
        // `ids` selects the objects it names.
        select(&mut s, &[a, b]);
        let (_, before) = path_metrics_measured();
        let got = s.selection_path_metrics().unwrap();
        assert_eq!(path_metrics_measured().1 - before, measured, "{command} {params}");
        assert!((got.area - area).abs() < 1e-6, "{command} {params}: {got:?}");
    }

    let st = s.doc_mut().unwrap();
    let doc = Arc::make_mut(&mut st.doc);
    let NodeKind::Path { path, .. } = &mut doc.node_mut(a).unwrap().kind else { panic!("expected a path") };
    let anchor = &mut path.subpaths[0].anchors[1];
    anchor.p.x += 1e-10;
    anchor.h_in.x += 1e-10;
    anchor.h_out.x += 1e-10;
    st.revision += 1;

    let (_, before) = path_metrics_measured();
    s.selection_path_metrics().unwrap();
    assert_eq!(path_metrics_measured().1 - before, 1, "a tiny shape edit");
}

/// The metrics follow a fill rule changed without moving a point, and the document in front.
#[test]
fn the_path_metrics_follow_the_fill_rule_and_the_document() {
    use craft_geom::{FillRule, Point, SubPath};

    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let square = |at: f64, side: f64| {
        SubPath::polyline(&[(at, at), (at + side, at), (at + side, at + side), (at, at + side)].map(|(x, y)| Point::new(x, y)), true)
    };
    for (new_rule, area) in [(FillRule::NonZero, 100.0), (FillRule::EvenOdd, 64.0)] {
        let st = s.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let NodeKind::Path { path, live, rule, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a path") };
        path.subpaths = vec![square(0.0, 10.0), square(2.0, 6.0)];
        *live = None;
        *rule = new_rule;
        st.revision += 1;
        let got = s.selection_path_metrics().unwrap();
        assert!((got.area - area).abs() < 1e-6, "{new_rule:?}: {got:?}");
    }

    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let same_id = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    assert_eq!(same_id, id, "the documents number their objects alike");
    s.doc_mut().unwrap().revision = 7;
    assert_eq!(s.selection_path_metrics().map(|m| m.area), Some(25.0));
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.doc_mut().unwrap().revision = 7;
    assert!((s.selection_path_metrics().unwrap().area - 64.0).abs() < 1e-6, "the first document again");
}

#[test]
fn a_distant_single_anchor_does_not_change_the_area_of_a_thin_strip() {
    use craft_geom::{Point, SubPath};

    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 1.0);
    let st = s.doc_mut().unwrap();
    let doc = Arc::make_mut(&mut st.doc);
    let NodeKind::Path { path, live, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a path") };
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 0.001), (0.0, 0.001)].map(|(x, y)| Point::new(x, y));
    path.subpaths = vec![SubPath::polyline(&[Point::new(0.0, -1e9)], true), SubPath::polyline(&corners, true)];
    *live = None;
    st.revision += 1;

    let got = s.selection_path_metrics().unwrap();
    // Measured from the distant point, the strip's height is rounded and the area is off by about 5e-6.
    assert!((got.area - 0.1).abs() < 1e-9, "{got:?}");
}

/// An anchor far away, whose own coordinates round more than a thin strip is high, does not hide that the
/// strip got higher, in place or with a move of the whole path.
#[test]
fn a_distant_anchor_does_not_hide_an_edit_of_a_thin_strip() {
    use craft_geom::{Point, SubPath, Vec2};

    for by in [Vec2::ZERO, Vec2::new(8.0, 0.0)] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 1.0);
        let mut areas = vec![];
        for (height, by) in [(0.001, Vec2::ZERO), (0.001001, by)] {
            let st = s.doc_mut().unwrap();
            let doc = Arc::make_mut(&mut st.doc);
            let NodeKind::Path { path, live, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a path") };
            let corners = [(0.0, 0.0), (1e5, 0.0), (1e5, height), (0.0, height)].map(|(x, y)| Point::new(x, y) + by);
            path.subpaths = vec![SubPath::polyline(&[Point::new(0.0, -9e8) + by], true), SubPath::polyline(&corners, true)];
            *live = None;
            st.revision += 1;
            areas.push(s.selection_path_metrics().unwrap().area);
        }
        let [low, high] = areas[..] else { panic!("two areas: {areas:?}") };
        assert!((low - 100.0).abs() < 1e-6 && (high - 100.1).abs() < 1e-6, "moved by {by:?}: {areas:?}");
    }
}

/// Putting the shown picks back takes one selection change and the same walks over the selected objects for 2 paths and
/// for 40, each with all its points and segments picked. A selection change for each path's segments needs more for 40.
#[test]
fn the_shown_picks_come_back_in_one_selection_change_however_many_paths_have_them() {
    let work = |paths: usize| {
        let mut s = session();
        let third = rect(&mut s, 700.0, 500.0, 20.0, 20.0);
        let picked: Vec<NodeId> =
            (0..paths).map(|i| rect(&mut s, 100.0 + (i % 10) as f64 * 40.0, 100.0 + (i / 10) as f64 * 40.0, 20.0, 20.0)).collect();
        s.select(|_, sel| {
            sel.set(picked.iter().copied());
            for id in &picked {
                sel.anchors.insert(*id, (0..4).map(|anchor| (0, anchor)).collect());
                sel.segments.insert(*id, (0..4).map(|segment| (0, segment)).collect());
            }
        })
        .unwrap();
        s.select_tool("directSelection", no_snapping()).unwrap();
        let shown = s.shown_document();
        let length = s.selection_path_length().unwrap() * 1.5;
        s.execute("object.setLength", &json!({"length": length, "origin": [100, 100]})).unwrap();
        s.set_press_shown(shown);
        let before = (s.doc().unwrap().selections, OBJECTS_WALKS.get());
        let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 700.0, 500.0).with_mods(mods), no_snapping()).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!(selection.partial(third).map(|anchors| anchors.len()), Some(1), "{paths} paths: the anchor clicked");
        assert_eq!(selection.segments.len(), paths);
        assert_eq!(selection.segments.values().map(|segments| segments.len()).sum::<usize>(), paths * 4);
        (s.doc().unwrap().selections - before.0, OBJECTS_WALKS.get() - before.1)
    };
    assert_eq!(work(40), work(2), "selection changes and walks over the selected objects");
}
