//! Drawing / path-editing tools driven through the session (tools → actions → `path.*` commands).

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::tooling::ViewInfo;
use crate::*;

include!("support/draw2.rs");

/// The document without its creation time, the selection and the new-art paints.
type Drawn = (vectorcraft_doc::Document, vectorcraft_doc::Selection, vectorcraft_tools::PaintDefaults);

fn drawn(s: &Session) -> Drawn {
    let st = s.doc().unwrap();
    let mut doc = (*st.doc).clone();
    // `file.new` stamps the time in seconds, which differs between two sessions made a second apart.
    doc.metadata.created = None;
    (doc, st.selection.clone(), s.paint.clone())
}

/// Draws `pts` with the Pencil in a session that `setup` prepared, handing the drag's samples and the release to the
/// session in groups of 4, the release in the last group: through [`Session::pointer_samples`] with `by_frame`, else
/// one at a time through [`Session::pointer`]. What [`drawn`] gives after each group, the previews each group ran,
/// and the previews a group runs when its drags preview once: one for its drags and one for its release.
fn pencil_in_frames(setup: &dyn Fn(&mut Session), pts: &[(f64, f64)], by_frame: bool) -> (Vec<Drawn>, Vec<usize>, Vec<usize>) {
    let mut s = session();
    setup(&mut s);
    let v = view();
    s.select_tool("pencil", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1), v).unwrap();
    let mut samples: Vec<PointerEvent> = pts[1..].iter().map(|&(x, y)| PointerEvent::new(PointerKind::Drag, x, y)).collect();
    let l = pts[pts.len() - 1];
    samples.push(PointerEvent::new(PointerKind::Up, l.0, l.1));
    let (mut states, mut previews, mut once) = (vec![], vec![], vec![]);
    for group in samples.rchunks(4).rev() {
        let has = |kind| usize::from(group.iter().any(|ev| ev.kind == kind));
        once.push(has(PointerKind::Drag) + has(PointerKind::Up));
        let before = crate::session::previews_run();
        if by_frame {
            let (fed, r) = s.pointer_samples(group, v);
            r.unwrap();
            assert_eq!(fed, group.len(), "every sample fed");
        } else {
            for ev in group {
                s.pointer(ev, v).unwrap();
            }
        }
        previews.push(crate::session::previews_run() - before);
        states.push(drawn(&s));
    }
    (states, previews, once)
}

/// The drag samples of a frame of up to 4 Pencil samples run one preview, the last sample's, before the release when
/// the frame ends with it, and leave the document, the selection and the new-art paints as handing the samples over one
/// by one does, after every frame: for a new stroke, for strokes that continue a selected path at its end and at its
/// start, and with New Art Has Basic Appearance off and an empty starting selection. Every sample is previewed when
/// inheriting a selected gradient, with two selected paths in a group, during a Global Edit, or with Objects on Path selected.
#[test]
fn pencil_samples_of_one_frame_run_one_preview() {
    let none = |_: &mut Session| {};
    let selected_line = |s: &mut Session| {
        line(s, 100.0, 100.0, 200.0, 100.0);
    };
    let not_basic = |s: &mut Session| {
        rect(s, 400.0, 400.0, 50.0, 50.0);
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
    };
    let selected_gradient = |s: &mut Session| {
        rect(s, 400.0, 400.0, 50.0, 50.0);
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear", "start": [400, 400], "end": [400, 450]}})).unwrap();
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        s.select_tool("pencil", view()).unwrap();
        s.set_tool_option("fill", &json!(true));
        s.set_tool_option("keepSelected", &json!(true));
    };
    let grouped_paths = |s: &mut Session| {
        let a = line(s, 100.0, 100.0, 200.0, 100.0);
        let b = line(s, 400.0, 200.0, 420.0, 200.0);
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    };
    let new_stroke = wave(100.0, 180.0, 300.0);
    let wavy =
        |x0: f64, step: f64| -> Vec<(f64, f64)> { (0..=40).map(|i| (x0 + step * f64::from(i), 101.0 + 10.0 * (f64::from(i) / 6.0).sin())).collect() };
    let (past_end, before_start) = (wavy(202.0, 2.0), wavy(99.0, -2.0));
    // A Global Edit preview also changes the other members, which the tool reads for its next sample.
    let global_edit = |s: &mut Session| {
        let a = line(s, 100.0, 100.0, 200.0, 100.0);
        line(s, 100.0, 140.0, 200.0, 140.0);
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], true);
    };
    // Continuing the spine of an Objects on Path group moves the attached art, so every sample is previewed.
    let objects_on_path = |s: &mut Session| {
        let spine = line(s, 100.0, 100.0, 200.0, 100.0);
        let attached = line(s, 400.0, 200.0, 420.0, 200.0);
        s.execute("object.objectsOnPath.attach", &json!({"path": spine.0, "ids": [attached.0]})).unwrap();
        s.execute("select.set", &json!({"ids": [spine.0]})).unwrap();
    };
    // The name, the setup, the stroke, the paths after the release, and whether a frame previews once.
    type Case<'a> = (&'a str, &'a dyn Fn(&mut Session), &'a [(f64, f64)], usize, bool);
    let cases: [Case; 8] = [
        ("new stroke", &none, &new_stroke, 1, true),
        ("continues the end", &selected_line, &past_end, 1, true),
        ("continues the start", &selected_line, &before_start, 1, true),
        ("basic appearance off", &not_basic, &new_stroke, 2, true),
        (
            "inherits a selected gradient",
            &selected_gradient,
            &[(100.0, 180.0), (120.0, 180.0), (140.0, 180.0), (160.0, 200.0), (180.0, 220.0), (200.0, 230.0)],
            2,
            false,
        ),
        ("two selected paths in a group", &grouped_paths, &past_end, 2, false),
        ("global edit", &global_edit, &past_end, 2, false),
        ("objects on path", &objects_on_path, &past_end, 2, false),
    ];
    for (name, setup, pts, path_count, once) in cases {
        let (one_by_one, each, _) = pencil_in_frames(setup, pts, false);
        let (by_frames, previews, expected) = pencil_in_frames(setup, pts, true);
        if once {
            assert_eq!(previews, expected, "{name}: one preview for the drags of a frame, and one for its release");
        } else {
            assert_eq!(previews, each, "{name}: a preview per sample");
        }
        assert_eq!(by_frames.len(), one_by_one.len(), "{name}");
        for (k, (a, b)) in by_frames.iter().zip(&one_by_one).enumerate() {
            assert!(a == b, "{name}: state {k} differs from handing the samples over one by one");
        }
        let mut paths = 0;
        by_frames[by_frames.len() - 1].0.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(paths, path_count, "{name}: paths after the release");
    }
}

/// One call that carries a Pencil release and the next stroke's press and drags previews every drag of the second
/// stroke when that stroke begins with the first one selected and New Art Has Basic Appearance off, and leaves the
/// document, the selection and the new-art paints as handing the events over one by one does.
#[test]
fn pencil_samples_spanning_two_strokes_decide_again_after_the_press() {
    let v = view();
    let setup = || {
        let mut s = session();
        rect(&mut s, 400.0, 400.0, 50.0, 50.0);
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear", "start": [400, 400], "end": [400, 450]}})).unwrap();
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("pencil", v).unwrap();
        s.set_tool_option("fill", &json!(true));
        s.set_tool_option("keepSelected", &json!(true));
        assert!(s.doc().unwrap().selection.is_empty());
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        for (x, y) in [(120.0, 100.0), (140.0, 120.0), (160.0, 130.0)] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
        }
        s
    };
    let mut batched = setup();
    let mut individual = setup();
    let mut samples = vec![PointerEvent::new(PointerKind::Up, 160.0, 130.0), PointerEvent::new(PointerKind::Down, 100.0, 220.0)];
    let drags = [
        (120.0, 220.0),
        (140.0, 220.0),
        (160.0, 220.0),
        (180.0, 220.0),
        (200.0, 220.0),
        (220.0, 240.0),
        (240.0, 260.0),
        (260.0, 280.0),
        (280.0, 290.0),
        (300.0, 300.0),
    ];
    samples.extend(drags.iter().map(|&(x, y)| PointerEvent::new(PointerKind::Drag, x, y)));
    let before = crate::session::previews_run();
    let (fed, result) = batched.pointer_samples(&samples, v);
    result.unwrap();
    let batched_previews = crate::session::previews_run() - before;
    assert_eq!(fed, samples.len(), "every sample fed");
    let before = crate::session::previews_run();
    individual.pointer(&samples[0], v).unwrap();
    let release_previews = crate::session::previews_run() - before;
    assert!(!individual.doc().unwrap().selection.is_empty());
    for ev in &samples[1..] {
        individual.pointer(ev, v).unwrap();
    }
    let individual_previews = crate::session::previews_run() - before;
    assert_eq!(individual_previews, drags.len() + release_previews, "each drag runs a preview");
    assert_eq!(batched_previews, individual_previews, "the batch runs every preview");
    assert!(drawn(&batched) == drawn(&individual), "document, selection and new-art paints match");
}

/// Presses on the first of two selected rectangles with `tool` and optionally holds Cmd through the release.
/// Feeds eight drags in one [`Session::pointer_samples`] call or one at a time, with the two opening drags optionally
/// included. Returns the preview count, whether the open move counts as the selection tool's, the interaction label,
/// and what [`drawn`] gives after the release.
fn move_two_rects(tool: &str, cmd: bool, by_frame: bool, include_opening: bool) -> (usize, bool, Option<String>, Drawn) {
    let mut s = session();
    let v = view();
    let a = rect(&mut s, 50.0, 50.0, 40.0, 40.0);
    let b = rect(&mut s, 110.0, 50.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.select_tool(tool, v).unwrap();
    let event = |kind, x, y| {
        let mut ev = PointerEvent::new(kind, x, y);
        ev.mods.cmd = cmd;
        ev
    };
    s.pointer(&event(PointerKind::Down, 70.0, 70.0), v).unwrap();
    let opening = [event(PointerKind::Drag, 80.0, 75.0), event(PointerKind::Drag, 90.0, 75.0)];
    let mut drags = vec![];
    if include_opening {
        assert!(!s.tool_moves_selection(), "the move has yet to open");
        drags.extend(opening);
    } else {
        for ev in &opening {
            s.pointer(ev, v).unwrap();
        }
    }
    drags.extend((1..=8).map(|i| event(PointerKind::Drag, 90.0 + 10.0 * f64::from(i), 75.0 + 7.0 * f64::from(i % 3))));
    let before = crate::session::previews_run();
    if by_frame {
        let (fed, r) = s.pointer_samples(&drags, v);
        r.unwrap();
        assert_eq!(fed, drags.len(), "every drag fed");
    } else {
        for ev in &drags {
            s.pointer(ev, v).unwrap();
        }
    }
    let previews = crate::session::previews_run() - before;
    let label = s.doc().unwrap().interaction.as_ref().map(|it| it.label.clone());
    let moves = s.tool_moves_selection();
    s.pointer(&event(PointerKind::Up, 170.0, 77.0), v).unwrap();
    (previews, moves, label, drawn(&s))
}

/// The drags of one frame of the selection tool's move of two selected objects run one preview, the last drag's, and
/// leave the document and selection as handing them over one at a time does. Cmd can lend the selection tool, and a
/// batch that opens the move can also preview its opening drag. Direct Selection and Group Selection preview every drag.
#[test]
fn selection_tool_move_of_several_objects_runs_one_preview_per_frame() {
    let (one_by_one, moves, label, separate) = move_two_rects("selection", false, false, false);
    assert!(moves, "the selection tool's open move counts");
    assert_eq!(label.as_deref(), Some("Move"));
    assert_eq!(one_by_one, 8, "each drag handed over alone runs its preview");
    let (batched, _, _, grouped) = move_two_rects("selection", false, true, false);
    assert_eq!(batched, 1, "the frame's drags run one preview");
    assert!(grouped == separate, "document and selection match");

    let (one_by_one, moves, label, separate) = move_two_rects("directSelection", false, false, false);
    assert!(!moves, "a Direct Selection move is not the selection tool's");
    assert_eq!(label.as_deref(), Some("Move"));
    assert_eq!(one_by_one, 8, "each Direct Selection drag handed over alone runs its preview");
    let (batched, _, _, grouped) = move_two_rects("directSelection", false, true, false);
    assert_eq!(batched, one_by_one, "each Direct Selection drag runs its preview");
    assert!(grouped == separate, "document and selection match");

    let (one_by_one, moves, label, separate) = move_two_rects("groupSelection", false, false, false);
    assert!(!moves, "a Group Selection move is not the selection tool's");
    assert_eq!(label.as_deref(), Some("Move"));
    assert_eq!(one_by_one, 8, "each Group Selection drag handed over alone runs its preview");
    let (batched, _, _, grouped) = move_two_rects("groupSelection", false, true, false);
    assert_eq!(batched, one_by_one, "each Group Selection drag runs its preview");
    assert!(grouped == separate, "document and selection match");

    let (batched, moves, label, _) = move_two_rects("rectangle", true, true, false);
    assert!(moves, "the selection tool's open move counts when lent by Cmd");
    assert_eq!(label.as_deref(), Some("Move"));
    assert_eq!(batched, 1, "the lent tool's batched drags run one preview");

    let (_, _, _, separate) = move_two_rects("selection", false, false, true);
    let (batched, moves, label, grouped) = move_two_rects("selection", false, true, true);
    assert!(moves, "the batch opens the selection tool's move");
    assert_eq!(label.as_deref(), Some("Move"));
    assert!(batched <= 2, "the opening and last drags account for at most two previews, got {batched}");
    assert!(grouped == separate, "document and selection match when the batch opens the move");
}
