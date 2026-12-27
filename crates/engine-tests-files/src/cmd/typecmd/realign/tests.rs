//! `text.setStyle {justify, keepPosition}`: point type keeps its longest line where it is.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextObject};

use crate::Session;

include!("../../../../../engine/src/tests/support/cmd/typecmd/realign/tests.rs");

/// Each alignment leaves one line where it is with `keepPosition`, and the anchor where it is
/// without it. Each is one undo step, which restores the alignment and the position together.
#[test]
fn keep_position_holds_the_text_and_without_it_the_anchor_stays() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "Stay put", "size": 20, "justify": "left"}));
    let start = line_start(&s, id, 0);
    for justify in ["center", "right", "left"] {
        let before = obj(&s, id);
        let steps = undo_steps(&s);
        align(&mut s, id, justify, true);
        assert!(near(line_start(&s, id, 0), start), "{justify}");
        let after = obj(&s, id);
        assert_ne!(after.para.justify, before.para.justify);
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(obj(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(obj(&s, id), after);
    }
    let anchor = obj(&s, id).xf;
    s.execute("text.setStyle", &json!({"id": id.0, "justify": "center"})).unwrap();
    assert_eq!(obj(&s, id).xf, anchor);
    assert!(line_start(&s, id, 0).x < start.x - 1.0, "the text moves about its anchor");
}

/// Strong negative tracking makes lines end before they start; the start of the one that runs farthest stays in place.
#[test]
fn negative_width_line_stays_in_place() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "illill\nil", "size": 20, "justify": "left"}));
    s.execute("text.setStyle", &json!({"id": id.0, "tracking": -1000})).unwrap();
    let t = obj(&s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [long, short] = [0, 1].map(|i| lay.lines[i].x1 - lay.lines[i].x0);
    assert!(long < short && short < 0.0, "tracking makes the widths negative");
    let start = line_start(&s, id, 0);
    for (justify, set) in [("center", Justify::Center), ("right", Justify::Right)] {
        let before = obj(&s, id).xf;
        align(&mut s, id, justify, true);
        let after = obj(&s, id);
        assert_eq!(after.para.justify, set);
        assert_ne!(after.xf, before, "{justify}");
        assert!(near(line_start(&s, id, 0), start), "{justify}");
    }
}

/// Aligning some of the paragraphs keeps the longest line of them all: the object moves when that
/// line is in one of them, and stays when it is not.
#[test]
fn some_paragraphs_keep_the_longest_line_of_the_whole_object() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 60, "y": 60, "text": "Short\nThe longest line", "size": 12, "justify": "left"}));
    let (short, long, xf) = (line_start(&s, id, 0), line_start(&s, id, 1), obj(&s, id).xf);
    s.execute("text.setStyle", &json!({"id": id.0, "start": 1, "end": 1, "justify": "center", "keepPosition": true})).unwrap();
    assert_eq!(obj(&s, id).xf, xf);
    assert!(near(line_start(&s, id, 1), long) && line_start(&s, id, 0).x < short.x - 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.setStyle", &json!({"id": id.0, "start": 8, "end": 8, "justify": "center", "keepPosition": true})).unwrap();
    let t = obj(&s, id);
    assert_eq!((t.para_at(0).justify, t.para_at(1).justify), (Justify::Left, Justify::Center));
    assert!(near(line_start(&s, id, 1), long) && line_start(&s, id, 0).x > short.x + 1.0);
}

/// Of lines that are equally long, the last one stays where it is.
#[test]
fn the_last_of_equally_long_lines_stays() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "Same\nSame", "size": 12, "justify": "left"}));
    let (first, last) = (line_start(&s, id, 0), line_start(&s, id, 1));
    for paragraph in [1, 6] {
        s.execute("text.setStyle", &json!({"id": id.0, "start": paragraph, "end": paragraph, "justify": "center", "keepPosition": true})).unwrap();
        assert!(near(line_start(&s, id, 1), last));
        assert_eq!(near(line_start(&s, id, 0), first), paragraph == 6, "both lines are centered at the end");
    }
}

/// Another attribute in the same call changes the type about its anchor, and the alignment then keeps the line that
/// gives: one call does what two do.
#[test]
fn a_size_in_the_same_call_is_set_before_the_alignment() {
    let make = |calls: &[Value]| {
        let mut s = session();
        let id = create(&mut s, json!({"x": 150, "y": 60, "text": "Grow", "size": 12, "justify": "right"}));
        for p in calls {
            s.execute("text.setStyle", p).unwrap();
        }
        (line_start(&s, id, 0), obj(&s, id))
    };
    let was = make(&[]).0;
    let one = make(&[json!({"size": 24, "justify": "left", "keepPosition": true})]);
    let two = make(&[json!({"size": 24}), json!({"justify": "left", "keepPosition": true})]);
    assert_eq!(one, two);
    assert!(one.0.x < was.x - 1.0, "the larger type grows from its right edge");
}

/// Of point type, area type and type on a path aligned together, only the point type moves.
#[test]
fn only_point_type_of_a_mixed_selection_moves() {
    let mut s = session();
    let point = create(&mut s, json!({"x": 20, "y": 30, "text": "Point", "size": 12, "justify": "left"}));
    let area = create(&mut s, json!({"x": 20, "y": 60, "text": "Area", "size": 12, "justify": "left", "area": {"width": 100, "height": 40}}));
    let path = s.execute("path.create", &json!({"d": "M20 150 L180 150"})).unwrap()["id"].clone();
    let on_path = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Path", "size": 12, "justify": "left"})).unwrap();
    let on_path = NodeId(on_path["id"].as_u64().unwrap());
    let (start, inside) = (line_start(&s, point, 0), line_start(&s, area, 0));
    let before = [obj(&s, area).xf, obj(&s, on_path).xf];
    let steps = undo_steps(&s);
    s.execute("text.setStyle", &json!({"ids": [point.0, area.0, on_path.0], "justify": "right", "keepPosition": true})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(near(line_start(&s, point, 0), start));
    assert_eq!([obj(&s, area).xf, obj(&s, on_path).xf], before);
    assert!(line_start(&s, area, 0).x > inside.x + 1.0, "area type aligns in its frame");
    for id in [point, area, on_path] {
        assert_eq!(obj(&s, id).para.justify, Justify::Right);
    }
}

/// Keep Point Type in Place When Changing Alignment: `prefs.set` turns it on in the saved preferences, and saved
/// preferences without it open with it off.
#[test]
fn saved_preferences_without_the_setting_open_with_it_off() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "keepPointTypeInPlace", "value": true})).unwrap();
    let mut saved = s.prefs.to_json();
    let opened = |v: &Value| serde_json::from_value::<crate::Prefs>(v.clone()).unwrap().keep_point_type_in_place;
    assert!(opened(&saved));
    saved.as_object_mut().unwrap().remove("keepPointTypeInPlace");
    assert!(!opened(&saved));
}
