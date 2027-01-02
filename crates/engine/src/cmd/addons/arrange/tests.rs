//! Arrange Tools' commands: the geometry each one leaves, one undo step each, when they are off,
//! and bad params refused without a change.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../tests/support/cmd/addons/arrange/tests.rs");

#[test]
fn match_keeps_the_proportion_of_a_very_thin_target() {
    let b = Rect::new(0.0, 0.0, 1e-10, 1.0);
    let [w, h] = super::match_goal("width", (1.0, 5.0), b);
    assert_eq!(w, 1.0);
    assert!((h - 1e10).abs() <= 1.0, "{h}");
    let [w, h] = super::match_goal("height", (5.0, 1.0), Rect::new(0.0, 0.0, 1.0, 1e-10));
    assert!((w - 1e10).abs() <= 1.0, "{w}");
    assert_eq!(h, 1.0);
    // A target with no width keeps its height.
    assert_eq!(super::match_goal("width", (1.0, 5.0), Rect::new(0.0, 0.0, 0.0, 3.0)), [1.0, 3.0]);
}

/// Each command that moves or sizes objects takes Transform Patterns as `patterns`, over the
/// preference, and refuses a value that is not true or false.
#[test]
fn transform_patterns_is_a_param_of_each_command_that_moves_objects() {
    for (cmd, p) in [
        ("addon.arrange.grid", json!({"layout": "row", "gapX": 30})),
        ("addon.arrange.offset", json!({"gap": 30})),
        ("addon.arrange.swap", json!({})),
        ("addon.arrange.replace", json!({"fit": "bounds"})),
        ("addon.arrange.size", json!({"width": 30})),
        ("addon.arrange.sort", json!({"by": "width", "apply": "width", "order": "descending"})),
    ] {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        select(&mut s, &[tile]);
        s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
        s.execute("object.pattern.done", &json!({})).unwrap();
        let a = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
        let b = rect(&mut s, 200.0, 100.0, 40.0, 20.0);
        s.execute("paint.setFill", &json!({"ids": [a.0, b.0], "swatch": "Dots"})).unwrap();
        s.execute("prefs.set", &json!({"key": "transformPatternTiles", "value": true})).unwrap();
        select(&mut s, &[a, b]);
        let with = |patterns: Value| {
            let mut given = p.clone();
            given["patterns"] = patterns;
            given
        };
        refuses(&mut s, cmd, &[with(json!(0)), with(json!("no"))]);
        let given = with(json!(false));
        s.execute(cmd, &given).unwrap();
        let (id, q) = s.journal.last().unwrap().clone();
        assert_eq!((id.as_str(), &q["patterns"]), (cmd, &json!(false)), "the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        select(&mut s, &[a, b]);
        s.execute(cmd, &p).unwrap();
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "{cmd} follows the preference without it");
    }
}

#[test]
fn group_overlapping_is_off_with_one_object_and_scales_to_many() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    assert!(!enabled(&s, "addon.arrange.groupOverlapping"));
    // A long row of pairs: each pair overlaps, neighbouring pairs don't.
    let rects: Vec<(usize, Rect)> =
        (0..4000).map(|i| (0, Rect::new(i as f64 * 10.0, 0.0, i as f64 * 10.0 + if i % 2 == 0 { 12.0 } else { 3.0 }, 5.0))).collect();
    let sets = super::overlapping(&rects);
    assert_eq!(sets.len(), 2000);
    assert!(sets.iter().all(|s| s.len() == 2 && s[1] == s[0] + 1));
}

/// The image a live tracing keeps as its first member stays there: grouping it with a member beside
/// it would end the tracing.
#[test]
fn grouping_by_place_keeps_the_source_image_of_a_tracing() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let raw: Vec<u8> = (0..40 * 40).map(|i| if (10..30).contains(&(i % 40)) && (10..30).contains(&(i / 40)) { 0 } else { 255 }).collect();
    let png = encode(&Image::from_raw(40, 40, ChannelLayout::Gray, SampleType::U8, raw).unwrap(), Format::Png, &EncodeOptions::default()).unwrap();
    let folder = vectorcraft_testkit::TempDir::new("group-rows-tracing");
    let path = folder.join("square.png");
    std::fs::write(&path, png).unwrap();
    let mut s = session();
    let image = s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": false})).unwrap()["ids"][0].clone();
    let trace = NodeId(s.execute("imageTrace.make", &json!({"id": image})).unwrap()["id"].as_u64().unwrap());
    let members: Vec<NodeId> = s.doc().unwrap().doc.node(trace).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    assert!(members.len() > 1, "{members:?}");
    s.select(|_, sel| sel.set(members.clone())).unwrap();
    for command in ["addon.arrange.groupRows", "addon.arrange.groupOverlapping"] {
        refuses(&mut s, command, &[json!({})]);
        assert!(crate::cmd::is_trace_source(&s.doc().unwrap().doc, members[0]), "{command}");
    }
}

/// A hidden member of a group does not make the group's row taller.
#[test]
fn group_rows_measures_only_the_members_a_group_shows() {
    let mut s = session();
    let shown = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let hidden = rect(&mut s, 0.0, 0.0, 20.0, 80.0);
    select(&mut s, &[shown, hidden]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    let below = rect(&mut s, 0.0, 40.0, 20.0, 20.0);
    select(&mut s, &[group, below]);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    assert_eq!(r["grouped"], json!(0), "the two are in different rows");
    let r = s.execute("addon.arrange.groupOverlapping", &json!({})).unwrap();
    assert_eq!(r["grouped"], json!(0), "and they don't overlap");
    // A group whose members are all hidden is nowhere.
    let over = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("object.setProps", &json!({"ids": [shown.0], "visible": false})).unwrap();
    select(&mut s, &[group, over]);
    for command in ["addon.arrange.groupRows", "addon.arrange.groupOverlapping"] {
        assert_eq!(s.execute(command, &json!({})).unwrap()["grouped"], json!(0), "{command}");
    }
}

/// A dialog's preview begins under the command's own label; OK on Columns names the step for them.
#[test]
fn a_kept_preview_of_columns_is_named_group_by_column() {
    for (direction, label) in [("column", "Group by Column"), ("row", "Group by Row")] {
        let mut s = session();
        let ids = [rect(&mut s, 0.0, 0.0, 20.0, 20.0), rect(&mut s, 5.0, 5.0, 20.0, 20.0)];
        select(&mut s, &ids);
        s.begin_interaction("Group by Row").unwrap();
        s.preview("addon.arrange.groupRows", &json!({"direction": "row"})).unwrap();
        s.preview("addon.arrange.groupRows", &json!({"direction": direction})).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some(label));
    }
}

#[test]
fn group_rows_documents_and_excludes_raster_effects_from_bounds() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {"x": 0, "y": 5, "blur": 0}})).unwrap();
    let b = rect(&mut s, 0.0, 21.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    let r = s.execute("addon.arrange.groupRows", &json!({})).unwrap();
    assert_eq!((r["grouped"].clone(), steps(&s)), (json!(0), n));
    assert_eq!(layer_children(&s), [a, b]);
    let spec = super::specs().into_iter().find(|c| c.id == "addon.arrange.groupRows").unwrap();
    assert!(spec.params.contains("excludes raster effects"));
}
