//! The script object model's swatches, color groups, spots, symbols, graphic styles and brushes.

use serde_json::{Value, json};

use crate::*;

include!("../../../engine/src/tests/support/script_dom_resources.rs");

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn swatch_names(s: &mut Session) -> Vec<String> {
    let l = s.execute("swatch.list", &json!({})).unwrap();
    l["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn swatches_are_live_and_keep_reserved_entries() {
    let (mut s, _) = doc();
    let names = swatch_names(&mut s);
    let out = log(
        &mut s,
        "var w = app.activeDocument.swatches; vc.log(w.length); vc.log(w.typename); vc.log(w.parent.typename);\
         vc.log(w[0].name); vc.log(w[1].name); vc.log(w[1].typename); vc.log(w[w.length] === undefined);\
         vc.log(w.getByName('Black').color.typename);",
    );
    assert_eq!(
        out,
        vec![
            json!(names.len()),
            json!("Swatches"),
            json!("Document"),
            json!(names[0]),
            json!("[Registration]"),
            json!("Swatch"),
            json!(true),
            json!("RGBColor")
        ]
    );
    let out = log(
        &mut s,
        "var w = app.activeDocument.swatches, n = w.add(); n.name = 'Script Ink';\
         var c = new RGBColor(); c.red = 10; c.green = 20; c.blue = 30; n.color = c;\
         vc.log(w.getByName('Script Ink').color.green); vc.log(n.name);",
    );
    assert_eq!(out, vec![json!(20), json!("Script Ink")]);
    assert!(swatch_names(&mut s).contains(&"Script Ink".to_string()));
    let steps = undo_steps(&s);
    log(&mut s, "app.activeDocument.swatches.removeAll();");
    assert_eq!(undo_steps(&s), steps + 1);
    let left = swatch_names(&mut s);
    assert_eq!(left, vec![names[0].clone(), "[Registration]".to_string()]);
    for script in ["app.activeDocument.swatches[1].name = 'R';", "app.activeDocument.swatches[0].remove();"] {
        assert!(failure(&mut s, script).contains("is built in"), "{script}");
    }
    let steps = undo_steps(&s);
    log(&mut s, "app.activeDocument.swatches.removeAll();");
    assert_eq!(undo_steps(&s), steps, "a removeAll with nothing to remove records no step");
}

/// Logs the names `getSelected()` gives, joined, with each call of `list()`.
const LIST_SELECTED: &str = "var w = app.activeDocument.swatches;\
    function list() { vc.log(w.getSelected().map(function (s) { return s.name; }).join('|')); }";

fn select_swatches(s: &mut Session, names: &[&str]) {
    s.active_mut().unwrap().selected_swatches = names.iter().map(|n| n.to_string()).collect();
}

#[test]
fn get_selected_gives_the_selected_swatches_in_panel_order() {
    let (mut s, _) = doc();
    let empty = "var e = app.activeDocument.swatches.getSelected(); vc.log(e instanceof Array); vc.log(e.length);";
    assert_eq!(log(&mut s, empty), vec![json!(true), json!(0)], "a run without a window has no selection");
    // The set holds the names in alphabetical order; one is no swatch's.
    select_swatches(&mut s, &["Bright Red", "Black", "White", "[None]", "No Such Swatch"]);
    let steps = undo_steps(&s);
    let out = log(&mut s, &format!("{LIST_SELECTED} list(); vc.log(w.getSelected()[1].typename);"));
    assert_eq!(out, vec![json!("[None]|White|Black|Bright Red"), json!("Swatch")]);
    assert_eq!(undo_steps(&s), steps, "reading the selection is no step");
}

#[test]
fn get_selected_follows_what_the_script_does_to_the_swatches() {
    let (mut s, _) = doc();
    select_swatches(&mut s, &["White", "Black"]);
    let out = log(
        &mut s,
        &format!(
            "{LIST_SELECTED} w.getSelected()[0].name = 'Paper'; list(); app.undo(); list();\
             w.getByName('White').remove(); list(); app.undo(); vc.log(w.getByName('White').name); list();\
             w.getByName('Black').remove(); vc.run('swatch.new', {{name: 'Black', color: '#ff0000'}}); list();"
        ),
    );
    assert_eq!(
        out,
        vec![json!("Paper|Black"), json!("White|Black"), json!("Black"), json!("White"), json!("Black"), json!("")],
        "a rename keeps a swatch selected; a deletion ends it, also when Undo or a new swatch brings the name back"
    );
}

/// Several swatches can have one name in an opened file, and the name finds the first: deleting or merging that one ends
/// its selection instead of leaving it to the next, also after Undo, and deleting a later one keeps it.
#[test]
fn a_deleted_swatch_does_not_leave_its_selection_to_another_of_its_name() {
    use vectorcraft_color::{Swatch, SwatchGroup};
    let named = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::rgb(0.0, 0.5, 0.5)), global: true, spot: false };
    for (command, params, left) in [
        ("swatch.delete", json!({"name": "Second"}), "Echo|Pair|Twin"),
        ("swatch.delete", json!({"name": "First"}), "Echo|Twin"),
        // The color group and the first swatch of the name.
        ("swatch.delete", json!({"name": "Twin"}), "Echo|Pair"),
        // Both color groups of the name.
        ("swatch.delete", json!({"name": "Mix"}), "Pair|Twin"),
        ("swatch.merge", json!({"names": ["Red", "Twin"]}), "Echo|Pair"),
    ] {
        let (mut s, _) = doc();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.swatches.push(named("Twin"));
        let groups: [(&str, &[&str]); 6] =
            [("First", &["Twin", "Pair"]), ("Second", &["Twin", "Pair"]), ("Twin", &[]), ("Mix", &[]), ("Mix", &["Echo"]), ("Last", &["Echo"])];
        for (group, swatches) in groups {
            d.swatch_groups.push(SwatchGroup { name: group.into(), swatches: swatches.iter().map(|n| named(n)).collect() });
        }
        select_swatches(&mut s, &["Echo", "Pair", "Twin"]);
        let selected = |s: &Session| s.active().unwrap().selected_swatches.iter().cloned().collect::<Vec<_>>().join("|");
        s.execute(command, &params).unwrap();
        for name in ["Echo", "Pair", "Twin"] {
            assert!(s.doc().unwrap().doc.swatch(name).is_some(), "{command} {params} leaves a swatch named {name}");
        }
        assert_eq!(selected(&s), left, "{command} {params}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(selected(&s), left, "Undo of {command} {params}");
    }
}

#[test]
fn swatches_add_saves_a_gradient_fill_as_a_gradient() {
    let (mut s, _) = doc();
    let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
    s.execute("paint.setFill", &json!({"gradient": ramp})).unwrap();
    let out = log(&mut s, "vc.log(app.activeDocument.swatches.add().color.typename);");
    assert_eq!(out, vec![json!("GradientColor")]);
}

/// Adds the gradient swatch `Dawn`: linear, red at 0, green at 50 and blue at 100.
fn dawn(s: &mut Session) {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("swatch.new", &json!({"name": "Dawn", "gradient": {"kind": "linear", "stops": stops}})).unwrap();
}

/// The gradient the swatch `name` holds.
fn ramp(s: &Session, name: &str) -> vectorcraft_color::Gradient {
    match &s.active().unwrap().doc.swatch(name).unwrap().paint {
        vectorcraft_color::Paint::Gradient(g) => g.gradient.clone(),
        p => panic!("{name} is not a gradient: {p:?}"),
    }
}

#[test]
fn gradients_add_list_rename_and_remove_gradient_swatches() {
    let (mut s, _) = doc();
    dawn(&mut s);
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, all = d.gradients, n = all.length, g = all.add(); vc.log(all.length - n); vc.log(all.typename);\
         vc.log(g.typename); vc.log(g.parent.typename); vc.log(g.type === GradientType.LINEAR); vc.log(g.gradientStops.length);\
         vc.log(g.gradientStops[0].color.red); vc.log(g.gradientStops[1].color.red);\
         g.name = 'Mist'; vc.log(all.getByName('Mist').name); vc.log(d.swatches.getByName('Mist').color.gradient.name);\
         g.type = GradientType.RADIAL; vc.log(g.type); d.gradients.getByName('Dawn').remove(); vc.log(all.length - n);",
    );
    let shown = ["Gradients", "Gradient", "Document"].map(|n| json!(n));
    let mut want = vec![json!(1)];
    want.extend(shown);
    want.extend([json!(true), json!(2), json!(255), json!(0), json!("Mist"), json!("Mist"), json!("GradientType.RADIAL"), json!(0)]);
    assert_eq!(out, want);
    assert_eq!(ramp(&s, "Mist").kind, vectorcraft_color::GradientKind::Radial);
    assert_eq!(undo_steps(&s), steps + 1, "a run is one undo step");
    log(&mut s, "app.activeDocument.gradients.removeAll();");
    let left = log(&mut s, "vc.log(app.activeDocument.gradients.length); vc.log(app.activeDocument.swatches.length > 2);");
    assert_eq!(left, vec![json!(0), json!(true)], "the other swatches stay");
}

/// The names of the document's patterns.
fn pattern_names(s: &Session) -> Vec<String> {
    s.active().unwrap().doc.patterns.iter().map(|p| p.name.clone()).collect()
}

/// Whether the swatch `name` holds the pattern `pattern`.
fn holds_pattern(s: &Session, name: &str, pattern: &str) -> bool {
    let d = &s.active().unwrap().doc;
    d.swatch(name).is_some_and(|w| matches!(&w.paint, vectorcraft_color::Paint::Pattern { pattern: p, .. } if p == pattern))
}

/// `patterns.add()` makes a pattern with no art and a swatch, which follows the pattern's rename and
/// is removed with it.
#[test]
fn patterns_add_list_rename_and_remove_with_their_swatches() {
    let (mut s, a) = doc();
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, all = d.patterns; vc.log([all.typename, all.parent.typename, all.length]);\
         var p = all.add(), q = all.add(); vc.log([p.typename, p.parent.typename, p.name, q.name, all.length]);\
         var w = d.swatches.getByName(p.name); p.name = 'Dots'; vc.log([p.name, w.name, w.color.pattern.name]);\
         vc.log([all.getByName('Dots').name, all.index(1).name, all[5] === undefined]);\
         w.name = 'Dot Swatch'; vc.log([p.name, w.color.pattern.name]);",
    );
    assert_eq!(
        out,
        vec![
            json!(["Patterns", "Document", 0]),
            json!(["Pattern", "Document", "New Pattern 1", "New Pattern 2", 2]),
            json!(["Dots", "Dots", "Dots"]),
            json!(["Dots", "New Pattern 2", true]),
            json!(["Dots", "Dots"]),
        ]
    );
    assert_eq!(undo_steps(&s), steps + 1, "a run is one undo step");
    assert_eq!(pattern_names(&s), ["Dots", "New Pattern 2"]);
    assert!(holds_pattern(&s, "Dot Swatch", "Dots"), "renaming a swatch keeps its pattern");
    assert!(s.active().unwrap().doc.pattern("Dots").unwrap().art.is_empty());

    s.execute("paint.setFill", &json!({"ids": [a.0], "pattern": "Dots"})).unwrap();
    let e = failure(&mut s, "var d = app.activeDocument, w = d.swatches.getByName('Dot Swatch'); d.patterns.getByName('Dots').remove(); w.name;");
    assert!(e.contains("Stale Swatch"), "{e}");
    let e = failure(&mut s, "var p = app.activeDocument.patterns.getByName('Dots'); p.remove(); p.name;");
    assert!(e.contains("Stale Pattern"), "{e}");
    assert_eq!(pattern_names(&s), ["Dots", "New Pattern 2"], "a failed run keeps the patterns");
    log(&mut s, "app.activeDocument.patterns.getByName('Dots').remove();");
    assert_eq!(pattern_names(&s), ["New Pattern 2"]);
    assert!(!swatch_names(&mut s).contains(&"Dot Swatch".to_string()));
    assert!(s.active().unwrap().doc.node(a).unwrap().appearance.fill_paint().is_none(), "the path it painted has no fill");
}

/// Several swatches can have one name in an opened file, and the name finds the first: renaming or
/// removing a pattern leaves the object of an earlier swatch with the name of the pattern's swatch.
#[test]
fn a_pattern_leaves_the_object_of_an_earlier_swatch_of_its_name() {
    for change in ["p.name = 'Stripes';", "p.remove();", "d.patterns.removeAll();"] {
        let (mut s, _) = doc();
        log(&mut s, "app.activeDocument.patterns.add().name = 'Dots';");
        s.edit("Same Name", |d, _| {
            let at = d.swatches.iter().position(|w| w.name == "Dots").unwrap();
            let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
            d.swatches.insert(at, vectorcraft_color::Swatch { name: "Dots".into(), paint, global: false, spot: false });
            Ok(())
        })
        .unwrap();
        let source = format!(
            "var d = app.activeDocument, p = d.patterns.getByName('Dots'), w = d.swatches.getByName('Dots'); {change}\
             vc.log([w.name, w.color.red]);"
        );
        assert_eq!(log(&mut s, &source), vec![json!(["Dots", 255])], "{change}");
    }
}

/// `patterns.removeAll()` deletes every pattern and the swatches that hold them in one undo step,
/// and keeps the other swatches.
#[test]
fn patterns_remove_all_is_one_step() {
    let (mut s, _) = doc();
    let kept = swatch_names(&mut s);
    log(&mut s, "var p = app.activeDocument.patterns; p.add(); p.add(); p.add();");
    assert_eq!(pattern_names(&s).len(), 3);
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.getByName('New Pattern 2'); d.patterns.removeAll(); vc.log(d.patterns.length);\
         try { w.name; } catch (e) { vc.log(e.message); }",
    );
    assert_eq!(out, vec![json!(0), json!("Stale Swatch")]);
    assert_eq!((undo_steps(&s), swatch_names(&mut s)), (steps + 1, kept));
    log(&mut s, "app.activeDocument.patterns.removeAll();");
    assert_eq!(undo_steps(&s), steps + 1, "nothing to remove records no step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pattern_names(&s).len(), 3, "one undo brings every pattern back");
}

/// A pattern's name must be free among the patterns and, when its swatch takes it too, among the
/// swatches and color groups. A pattern that is being edited is not removed.
#[test]
fn patterns_refuse_taken_names_and_removing_the_edited_pattern() {
    let (mut s, _) = doc();
    log(&mut s, "var p = app.activeDocument.patterns; p.add().name = 'A'; p.add().name = 'B';");
    let (before, names, steps) = (resources(&s), pattern_names(&s), undo_steps(&s));
    for (script, part) in [
        ("app.activeDocument.patterns[0].name = 'B';", "a Pattern named B already exists"),
        ("app.activeDocument.patterns[0].name = 'Black';", "a swatch or color group named Black already exists"),
        ("app.activeDocument.patterns[0].name = '';", "name cannot be empty"),
        ("app.activeDocument.patterns[0].name = 5;", "name must be a string"),
        ("app.activeDocument.patterns.getByName('C');", "Not found"),
        ("var p = app.activeDocument.patterns[0]; vc.run('pattern.options', {name: 'A', newName: 'C'}); p.name;", "Stale Pattern"),
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains(part), "{script}: {e}");
    }
    log(&mut s, "app.activeDocument.patterns[0].name = 'A';");
    assert_eq!((resources(&s), pattern_names(&s), undo_steps(&s)), (before, names, steps));
    s.execute("object.pattern.edit", &json!({"name": "A"})).unwrap();
    for script in ["app.activeDocument.patterns[0].remove();", "app.activeDocument.patterns.removeAll();"] {
        let e = failure(&mut s, script);
        assert!(e.contains("finish editing the pattern first"), "{script}: {e}");
    }
    assert_eq!(pattern_names(&s), ["A", "B"]);
}

/// A swatch takes the pattern of a `PatternColor`, and reads back a `PatternColor` of that Pattern.
#[test]
fn a_swatch_takes_a_pattern_color() {
    let (mut s, _) = doc();
    log(&mut s, "var p = app.activeDocument.patterns; p.add().name = 'A'; p.add().name = 'B';");
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.add(), c = new PatternColor(); w.name = 'Tile';\
         c.pattern = d.patterns.getByName('A'); w.color = c; vc.log([w.color.typename, w.color.pattern.name]);\
         c.pattern = d.patterns.getByName('B'); w.color = c; vc.log(w.color.pattern.name);",
    );
    assert_eq!(out, vec![json!(["PatternColor", "A"]), json!("B")]);
    assert!(holds_pattern(&s, "Tile", "B"));
    assert_eq!(undo_steps(&s), steps + 1);
    log(&mut s, "var w = app.activeDocument.swatches.getByName('Tile'); w.color = w.color;");
    assert_eq!(undo_steps(&s), steps + 1, "the pattern a swatch holds is no change");
    let before = resources(&s);
    for (script, part) in [
        ("var d = app.activeDocument; d.swatches.getByName('Tile').color = new PatternColor();", "PatternColor.pattern must be a Pattern"),
        // The determinant is 0.1, and the inverse is past the largest number.
        (
            "var d = app.activeDocument, c = new PatternColor(); c.pattern = d.patterns.getByName('A'); c.matrix.mValueA = 1e-309; c.matrix.mValueD = 1e308;\
             d.swatches.getByName('Tile').color = c;",
            "PatternColor.matrix cannot be undone",
        ),
        ("var d = app.activeDocument; d.swatches[0].color = d.swatches.getByName('Tile').color;", "is built in"),
        ("var d = app.activeDocument; d.spots.add().color = d.swatches.getByName('Tile').color;", "assigning a PatternColor is not available yet"),
        (
            "var d = app.activeDocument, w = d.swatches.getByName('Black'); d.swatchGroups.add().addSwatch(w); w.color = d.swatches.getByName('Tile').color;",
            "which holds solid colors only",
        ),
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains(part), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let e = failure(&mut s, "var a = app.documents[1], b = app.documents[0], w = b.swatches.add(); w.color = a.swatches.getByName('Tile').color;");
    assert!(e.contains("Cross-document"), "{e}");
}

#[test]
fn gradient_stops_read_and_take_new_values() {
    let (mut s, _) = doc();
    dawn(&mut s);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.gradients.getByName('Dawn'), t = g.gradientStops, a = t[0], m = t[1];\
         vc.log(m.rampPoint); vc.log(m.midPoint); vc.log(m.opacity); vc.log(m.color.green); vc.log(m.parent.name); vc.log(t.parent.name);\
         a.midPoint = 60; a.opacity = 25; var c = new RGBColor(); c.red = 51; c.green = 102; c.blue = 153; m.color = c;\
         var ink = new SpotColor(); ink.spot = d.spots.getByName('Ink'); ink.tint = 40; t[2].color = ink;\
         vc.log(t[2].color.spot.name); vc.log(t[2].color.tint);\
         a.rampPoint = 80; vc.log(a.rampPoint); vc.log(t[0].color.red); vc.log(t[1].opacity); vc.log(m.color.green);",
    );
    let want = [json!(50), json!(50), json!(100), json!(255), json!("Dawn"), json!("Dawn"), json!("Ink"), json!(40)];
    let moved = [json!(80), json!(51), json!(25), json!(102)];
    assert_eq!(out, [&want[..], &moved[..]].concat());
    let stops = ramp(&s, "Dawn").stops;
    let shown: Vec<_> = stops.iter().map(|w| (w.offset, w.midpoint, w.opacity, w.swatch.as_deref(), w.tint)).collect();
    assert_eq!(shown, [(0.5, 0.5, 1.0, None, 1.0), (0.8, 0.6, 0.25, None, 1.0), (1.0, 0.5, 1.0, Some("Ink"), 0.4)]);
}

#[test]
fn gradient_stops_are_added_and_removed_down_to_two() {
    let (mut s, _) = doc();
    dawn(&mut s);
    let out = log(
        &mut s,
        "var t = app.activeDocument.gradients.getByName('Dawn').gradientStops, last = t[2], n = t.add();\
         vc.log(t.length); vc.log(n.rampPoint); vc.log(last.rampPoint); vc.log(t.index(3).color.blue); vc.log(t[4] === undefined);\
         n.remove(); try { n.rampPoint; } catch (e) { vc.log(e.message); }\
         t.add(); t.removeAll(); vc.log(t.length); vc.log(t[0].color.red); vc.log(last.rampPoint);\
         try { t[0].remove(); } catch (e) { vc.log(e.message); } try { t.getByName('x'); } catch (e) { vc.log(e.message); }",
    );
    let want = [json!(4), json!(75), json!(100), json!(255), json!(true), json!("Stale GradientStop"), json!(2), json!(255), json!(100)];
    assert_eq!(out[..want.len()], want);
    assert_eq!(out[want.len()], json!("a gradient keeps at least two stops"));
    assert!(out[want.len() + 1].as_str().unwrap().contains("Not found"), "{out:?}");
    assert_eq!(ramp(&s, "Dawn").stops.len(), 2);
}

#[test]
fn a_stop_added_between_two_spots_takes_the_color_shown_there() {
    let (mut s, _) = doc();
    for (name, color) in [("Rouge", "#ff0000"), ("Bleu", "#0000ff")] {
        s.execute("swatch.new", &json!({"name": name, "color": color, "spot": true})).unwrap();
    }
    let stops = json!([{"offset": 0, "swatch": "Rouge"}, {"offset": 1, "swatch": "Bleu"}]);
    s.execute("swatch.new", &json!({"name": "Duo", "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    let plain = ramp(&s, "Duo");
    let shown = vectorcraft_doc::inks::shown_gradient(&s.active().unwrap().doc, &plain).unwrap().sample(0.5).0.to_rgb();
    log(&mut s, "app.activeDocument.gradients.getByName('Duo').gradientStops.add();");
    let added = ramp(&s, "Duo").stops[1].color.to_rgb();
    let apart = |a: [f32; 3], b: [f32; 3]| a.into_iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(apart(added, shown) < 0.005, "{added:?} {shown:?}");
    assert!(apart(added, plain.sample(0.5).0.to_rgb()) > 0.05, "{added:?}");
}

#[test]
fn gradient_stops_stay_live_when_a_linked_spot_changes() {
    let (mut s, _) = doc();
    dawn(&mut s);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.gradients.getByName('Dawn').gradientStops, a = t[0], b = t[1], ink = d.spots.getByName('Ink');\
         var i = new SpotColor(); i.spot = ink; b.color = i; ink.name = 'Brand'; var c = new RGBColor(); c.red = 255; ink.color = c;\
         a.rampPoint = 20; vc.log(t[0].rampPoint); vc.log(b.color.spot.name); vc.log(b.rampPoint);",
    );
    assert_eq!(out, vec![json!(20), json!("Brand"), json!(50)]);
}

#[test]
fn gradient_stops_held_out_of_order_are_listed_by_ramp_point() {
    let (mut s, _) = doc();
    dawn(&mut s);
    s.edit("Shuffle", |d, _| {
        let Some(vectorcraft_color::Paint::Gradient(g)) = d.swatch_mut("Dawn").map(|w| &mut w.paint) else { panic!("Dawn is a gradient") };
        g.gradient.stops.rotate_right(1);
        g.gradient.stops[0].midpoint = 0.05;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let out =
        log(&mut s, "var t = app.activeDocument.gradients.getByName('Dawn').gradientStops; t[2].midPoint = t[2].midPoint; vc.log(t[2].midPoint);");
    assert_eq!((out, undo_steps(&s)), (vec![json!(5)], steps), "a midpoint past the range reads back without a change");
    let out = log(
        &mut s,
        "var t = app.activeDocument.gradients.getByName('Dawn').gradientStops, a = t[0]; vc.log(a.rampPoint); a.opacity = 50; vc.log(a.color.red);\
         vc.log(a.opacity); vc.log(t[2].rampPoint); vc.log(t[2].opacity);",
    );
    assert_eq!(out, vec![json!(0), json!(255), json!(50), json!(100), json!(100)]);
}

#[test]
fn assigning_a_type_keeps_the_stops_and_their_objects() {
    let (mut s, _) = doc();
    dawn(&mut s);
    let freeform = json!({"kind": "freeform", "freeform": {"points": [{"at": [20, 20], "color": "#ff0000"}, {"at": [80, 80], "color": "#0000ff"}]}});
    s.execute("swatch.new", &json!({"name": "Cloud", "gradient": freeform})).unwrap();
    // A file can hold a midpoint past the range, which moves into it with the change of type.
    s.edit("Midpoint", |d, _| {
        let Some(vectorcraft_color::Paint::Gradient(g)) = d.swatch_mut("Dawn").map(|w| &mut w.paint) else { panic!("Dawn is a gradient") };
        g.gradient.stops[0].midpoint = 0.05;
        Ok(())
    })
    .unwrap();
    let out = log(
        &mut s,
        "var g = app.activeDocument.gradients.getByName('Dawn'), a = g.gradientStops[0]; vc.log(a.midPoint); g.type = GradientType.RADIAL;\
         vc.log(a.midPoint); vc.log(a.color.red);",
    );
    assert_eq!(out, vec![json!(5), json!(13), json!(255)]);
    // The stops of a freeform gradient are its points, also when it was given no stops.
    let out = log(
        &mut s,
        "var g = app.activeDocument.gradients.getByName('Cloud'), t = g.gradientStops, a = t[0], b = t[1]; vc.log(g.type === undefined);\
         vc.log(a.color.red); vc.log(a.color.green); vc.log(b.color.blue); g.type = GradientType.LINEAR;\
         vc.log(a.color.green); vc.log(b.color.blue); a.opacity = 40; vc.log(t[0].opacity);",
    );
    assert_eq!(out, vec![json!(true), json!(255), json!(0), json!(255), json!(0), json!(255), json!(40)]);
    assert_eq!(ramp(&s, "Cloud").kind, vectorcraft_color::GradientKind::Linear);
}

#[test]
fn the_stops_of_a_contour_gradient_change_while_the_preferences_do_not_offer_the_kind() {
    let (mut s, _) = doc();
    let contour = json!({"kind": "contour", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    assert!(!s.prefs.show_contour_gradient, "the preference is off by default");
    s.execute("swatch.new", &json!({"name": "Rim", "gradient": contour})).unwrap();
    let out = log(&mut s, "var t = app.activeDocument.gradients.getByName('Rim').gradientStops; t[0].opacity = 50; vc.log(t[0].opacity);");
    assert_eq!(out, vec![json!(50)]);
    let g = ramp(&s, "Rim");
    assert_eq!((g.kind, g.stops[0].opacity), (vectorcraft_color::GradientKind::Contour, 0.5));
    // A swatch of another kind of gradient takes one too.
    dawn(&mut s);
    s.execute("swatch.edit", &json!({"name": "Dawn", "paint": {"gradient": contour}})).unwrap();
    assert_eq!(ramp(&s, "Dawn").kind, vectorcraft_color::GradientKind::Contour);
}

#[test]
fn a_gradient_stop_goes_stale_when_other_code_changes_the_stops() {
    let (mut s, _) = doc();
    dawn(&mut s);
    let ramp = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}});
    let source = format!(
        "var g = app.activeDocument.gradients.getByName('Dawn'), a = g.gradientStops[0]; vc.run('swatch.edit', {{name: 'Dawn', paint: {ramp}}});\
         try {{ a.rampPoint; }} catch (e) {{ vc.log(e.message); }} vc.log(g.gradientStops[0].color.blue); g.remove();\
         try {{ g.gradientStops; }} catch (e) {{ vc.log(e.message); }}"
    );
    assert_eq!(log(&mut s, &source), vec![json!("Stale GradientStop"), json!(255), json!("Stale Gradient")]);
}

#[test]
fn a_linked_gradient_stop_goes_stale_when_an_unlinked_one_replaces_it() {
    let (mut s, _) = doc();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    let stops = |first: Value| json!({"kind": "linear", "stops": [first, {"offset": 1, "color": "#000000"}]});
    s.execute("swatch.new", &json!({"name": "Duo", "gradient": stops(json!({"offset": 0, "swatch": "Ink"}))})).unwrap();
    let ramp = json!({"gradient": stops(json!({"offset": 0, "color": "#ffffff"}))});
    let source = format!(
        "var g = app.activeDocument.gradients.getByName('Duo'), a = g.gradientStops[0]; vc.log(a.rampPoint);\
         vc.run('swatch.edit', {{name: 'Duo', paint: {ramp}}}); try {{ a.rampPoint = 10; }} catch (e) {{ vc.log(e.message); }}\
         vc.log(g.gradientStops[0].rampPoint);"
    );
    assert_eq!(log(&mut s, &source), vec![json!(0), json!("Stale GradientStop"), json!(0)]);
}

/// A 400 × 300 pt document with the spots `Ink` and `Other` and the gradient `Duo`, whose first stop
/// is linked to `Ink`. → it, and that gradient as `swatch.edit` takes it with the given first stop.
fn duo() -> (Session, impl Fn(Value) -> Value) {
    let (mut s, _) = doc();
    for (name, color) in [("Ink", "#204080"), ("Other", "#c02040")] {
        s.execute("swatch.new", &json!({"name": name, "color": color, "spot": true})).unwrap();
    }
    let gradient = |first: Value| json!({"kind": "linear", "stops": [first, {"offset": 1, "color": "#000000"}]});
    s.execute("swatch.new", &json!({"name": "Duo", "gradient": gradient(json!({"offset": 0, "swatch": "Ink"}))})).unwrap();
    (s, move |first| json!({"name": "Duo", "paint": {"gradient": gradient(first)}}))
}

/// The rampPoint of the held first stop of `Duo` after `change`, or the error it throws.
fn held_stop_after(s: &mut Session, change: &str) -> Vec<Value> {
    let source = format!(
        "var d = app.activeDocument, a = d.gradients.getByName('Duo').gradientStops[0]; {change}\
         try {{ vc.log(a.rampPoint); }} catch (e) {{ vc.log(e.message); }}"
    );
    log(s, &source)
}

#[test]
fn a_linked_gradient_stop_goes_stale_when_a_stop_with_another_link_replaces_it() {
    let (s, edit) = duo();
    let ink = match &s.active().unwrap().doc.swatch("Ink").unwrap().paint {
        vectorcraft_color::Paint::Solid { color, .. } => color.to_hex(),
        p => panic!("Ink is not a color: {p:?}"),
    };
    let (other, back) = (edit(json!({"offset": 0, "swatch": "Other"})), edit(json!({"offset": 0, "swatch": "Ink"})));
    let plain = edit(json!({"offset": 0, "color": ink}));
    for change in [
        format!("vc.run('swatch.edit', {other});"),
        // The replaced link's spot goes away afterwards.
        format!("vc.run('swatch.edit', {other}); vc.run('swatch.delete', {{name: 'Ink'}});"),
        format!("vc.run('swatch.edit', {other}); d.spots.getByName('Ink').name = 'Brand';"),
        // The stops are put back.
        format!("vc.run('swatch.edit', {other}); vc.run('swatch.edit', {back});"),
        format!("vc.run('command.batch', {{commands: [{{command: 'swatch.edit', params: {other}}}, {{command: 'swatch.edit', params: {back}}}]}});"),
        // A stop of the same color, linked to nothing.
        format!("vc.run('swatch.edit', {plain});"),
        "vc.run('swatch.merge', {names: ['Other', 'Ink']});".to_string(),
    ] {
        let (mut s, _) = duo();
        assert_eq!(held_stop_after(&mut s, &change), vec![json!("Stale GradientStop")], "{change}");
    }
}

/// `Flat` is a swatch that art does not link to, with the color of `Ink`, so that merging `Ink` into
/// it leaves the stop as deleting `Ink` does.
#[test]
fn a_linked_gradient_stop_goes_stale_when_its_spot_is_merged_into_a_plain_swatch_of_its_color() {
    let merge = "{command: 'swatch.merge', params: {names: ['Flat', 'Ink']}}";
    let stale = json!("Stale GradientStop");
    for (change, want) in [
        ("vc.run('swatch.merge', {names: ['Flat', 'Ink']});".to_string(), stale.clone()),
        (format!("vc.run('command.batch', {{commands: [{merge}]}});"), stale.clone()),
        // The step after the merge does not hide it, and the merge does not mark the step after it.
        (format!("vc.run('command.batch', {{commands: [{merge}, {{command: 'swatch.delete', params: {{name: 'Other'}}}}]}});"), stale.clone()),
        (
            "vc.run('command.batch', {commands: [{command: 'swatch.merge', params: {names: ['Flat', 'Other']}},\
             {command: 'swatch.delete', params: {name: 'Ink'}}]});"
                .to_string(),
            json!(0),
        ),
        // Redoing the merge, with the stop read again after the undo.
        (
            "vc.run('swatch.merge', {names: ['Flat', 'Ink']}); app.undo(); a = d.gradients.getByName('Duo').gradientStops[0];\
             vc.log(a.color.spot.name); app.redo();"
                .to_string(),
            stale,
        ),
        ("vc.run('swatch.delete', {name: 'Ink'});".to_string(), json!(0)),
    ] {
        let (mut s, _) = duo();
        s.execute("swatch.new", &json!({"name": "Flat", "color": "#204080"})).unwrap();
        let before = ramp(&s, "Duo").stops[0].color;
        assert_eq!(held_stop_after(&mut s, &change).last(), Some(&want), "{change}");
        let after = &ramp(&s, "Duo").stops[0];
        assert_eq!((after.color, after.swatch.as_deref()), (before, None), "{change}");
    }
}

#[test]
fn undoing_a_batch_that_linked_a_stop_to_a_new_spot_leaves_its_object_stale() {
    let (mut s, edit) = duo();
    let brand = edit(json!({"offset": 0, "swatch": "Brand"}));
    let source = format!(
        "var d = app.activeDocument; vc.run('command.batch', {{commands: [\
         {{command: 'swatch.new', params: {{name: 'Brand', color: '#00ff00', spot: true}}}}, {{command: 'swatch.edit', params: {brand}}},\
         {{command: 'swatch.delete', params: {{name: 'Ink'}}}}]}});\
         var t = d.gradients.getByName('Duo').gradientStops, a = t[0]; vc.log(a.color.spot.name); app.undo(); vc.log(t[0].color.spot.name);\
         try {{ vc.log(a.rampPoint); }} catch (e) {{ vc.log(e.message); }}"
    );
    assert_eq!(log(&mut s, &source), vec![json!("Brand"), json!("Ink"), json!("Stale GradientStop")]);
}

#[test]
fn a_stop_object_names_the_first_gradient_of_its_name() {
    let (mut s, _) = duo();
    dawn(&mut s);
    // A file can hold two swatches of one name.
    s.edit("Same Name", |d, _| {
        d.swatch_mut("Dawn").unwrap().name = "Duo".into();
        Ok(())
    })
    .unwrap();
    assert_eq!(held_stop_after(&mut s, "vc.run('swatch.new', {name: 'Extra', color: '#112233'});"), vec![json!(0)]);
}

#[test]
fn a_linked_gradient_stop_follows_what_happens_to_its_spot() {
    for change in [
        "vc.run('swatch.edit', {name: 'Ink', newName: 'Brand'});",
        "vc.run('swatch.edit', {name: 'Ink', color: '#00ff00'});",
        "vc.run('swatch.edit', {name: 'Ink', color: '#00ff00'}); vc.run('swatch.delete', {name: 'Ink'});",
        "vc.run('swatch.edit', {name: 'Ink', newName: 'Brand', color: '#00ff00'}); d.spots.getByName('Brand').remove();",
        "vc.run('command.batch', {commands: [{command: 'swatch.edit', params: {name: 'Ink', newName: 'Brand'}},\
         {command: 'swatch.edit', params: {name: 'Brand', newName: 'Third'}}]});",
        "vc.run('swatch.edit', {name: 'Ink', spot: false, global: false});",
    ] {
        let (mut s, _) = duo();
        assert_eq!(held_stop_after(&mut s, change), vec![json!(0)], "{change}");
    }
}

/// `swatch.delete` with `unlink: false` leaves a stop linked to no swatch, so a new color of that stop
/// is not the color of its spot.
#[test]
fn a_stop_linked_to_a_missing_swatch_goes_stale_when_its_color_changes() {
    for (color, want) in [("#ffffff", json!("Stale GradientStop")), ("#204080", json!(0))] {
        let (mut s, edit) = duo();
        s.execute("swatch.delete", &json!({"name": "Ink", "unlink": false})).unwrap();
        let before = ramp(&s, "Duo").stops[0].clone();
        assert_eq!(before.swatch.as_deref(), Some("Ink"), "the link stays");
        let change = edit(json!({"offset": 0, "color": color, "swatch": "Ink"}));
        assert_eq!(held_stop_after(&mut s, &format!("vc.run('swatch.edit', {change});")), vec![want], "{color}");
        assert_eq!(ramp(&s, "Duo").stops[0].swatch.as_deref(), Some("Ink"), "{color}: the edit keeps the link");
    }
}

/// Several swatches can have one name in an opened file, and the name finds the first: a gradient
/// after a spot of its name is not listed, and `removeAll` does not delete the spot in its place.
#[test]
fn a_gradient_with_the_name_of_an_earlier_spot_is_not_listed() {
    let (mut s, _) = duo();
    dawn(&mut s);
    s.edit("Same Name", |d, _| {
        d.swatch_mut("Dawn").unwrap().name = "Ink".into();
        Ok(())
    })
    .unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.gradients; for (var i = 0; i < g.length; i++) { if (g[i].name === 'Ink') vc.log('listed'); }\
         try { g.getByName('Ink'); } catch (e) { vc.log(e.message); } g.removeAll(); vc.log(g.length); vc.log(d.spots.getByName('Ink').name);",
    );
    assert_eq!(out, vec![json!("Not found"), json!(0), json!("Ink")]);
}

/// The stops that scripts read from a freeform gradient's points are the ones a path is painted
/// with, also when the swatch was given no stops or others.
#[test]
fn a_freeform_gradient_paints_a_path_with_the_colors_of_its_points() {
    let points = json!({"points": [{"at": [20, 20], "color": "#ff0000"}, {"at": [80, 80], "color": "#0000ff"}]});
    let others = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    for gradient in [json!({"kind": "freeform", "freeform": points}), json!({"kind": "freeform", "freeform": points, "stops": others})] {
        let (mut s, a) = doc();
        s.execute("swatch.new", &json!({"name": "Cloud", "gradient": gradient})).unwrap();
        run(
            &mut s,
            "var d = app.activeDocument, c = new GradientColor(); c.gradient = d.gradients.getByName('Cloud'); d.pathItems[0].fillColor = c;",
        )
        .unwrap();
        let Some(vectorcraft_color::Paint::Gradient(g)) = s.active().unwrap().doc.node(a).map(|n| n.appearance.fill_paint()) else {
            panic!("the path has a gradient fill")
        };
        let colors: Vec<[f32; 3]> = g.gradient.stops.iter().map(|s| s.color.to_rgb()).collect();
        assert_eq!(colors, [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], "{gradient}");
        // Its own color read back runs no command, also once the path holds points of its own.
        let again = "var p = app.activeDocument.pathItems[0]; p.fillColor = p.fillColor;";
        let steps = undo_steps(&s);
        log(&mut s, again);
        assert_eq!(undo_steps(&s), steps, "{gradient}");
        s.edit("Points", |d, _| {
            let fill = d.node_mut(a).unwrap().appearance.items.iter_mut().find_map(|it| match it {
                vectorcraft_doc::AppearanceItem::Fill(f) => Some(&mut f.paint),
                vectorcraft_doc::AppearanceItem::Stroke(_) => None,
            });
            let Some(vectorcraft_color::Paint::Gradient(g)) = fill else { panic!("the path has a gradient fill") };
            g.seed_freeform(craft_geom::Rect::new(10.0, 20.0, 40.0, 60.0), &|_| true);
            g.freeform.as_mut().unwrap().points[0].at.x += 3.0;
            Ok(())
        })
        .unwrap();
        let (held, steps) = (resources(&s), undo_steps(&s));
        log(&mut s, again);
        assert_eq!((resources(&s), undo_steps(&s)), (held, steps), "{gradient}: the points stay");
    }
}

#[test]
fn bad_gradient_values_throw_and_change_nothing() {
    let (mut s, _) = doc();
    dawn(&mut s);
    let freeform = json!({"kind": "freeform", "freeform": {"points": [{"at": [20, 20], "color": "#ff0000"}, {"at": [80, 80], "color": "#0000ff"}]}});
    s.execute("swatch.new", &json!({"name": "Cloud", "gradient": freeform})).unwrap();
    let (before, steps) = (resources(&s), undo_steps(&s));
    for (line, part) in [
        ("g.type = 'radial';", "GradientType.LINEAR or GradientType.RADIAL"),
        ("g.type = 1;", "GradientType.LINEAR or GradientType.RADIAL"),
        ("g.name = '';", "name"),
        ("t.rampPoint = 101;", "GradientStop.rampPoint must be from 0 to 100"),
        ("t.rampPoint = NaN;", "rampPoint"),
        ("t.midPoint = 12;", "GradientStop.midPoint must be from 13 to 87"),
        ("t.midPoint = '50';", "midPoint"),
        ("t.opacity = -1;", "GradientStop.opacity must be from 0 to 100"),
        ("t.color = new NoColor();", "GradientStop.color"),
        ("t.color = new GradientColor();", "GradientStop.color"),
        ("t.color = new SpotColor();", "SpotColor.spot must be a Spot"),
        ("g.gradientStops.index(9);", "Not found"),
        ("d.gradients.getByName('Black');", "Not found"),
        ("d.gradients.getByName('Cloud').gradientStops[0].opacity = 10;", "is a freeform gradient"),
    ] {
        let source = format!("var d = app.activeDocument, g = d.gradients.getByName('Dawn'), t = g.gradientStops[1]; {line}");
        let e = failure(&mut s, &source);
        assert!(e.contains(part), "{line}: {e}");
    }
    // Values the gradient has already run no command.
    log(
        &mut s,
        "var g = app.activeDocument.gradients.getByName('Dawn'), t = g.gradientStops[1]; g.type = g.type; g.name = g.name; t.color = t.color;\
         t.rampPoint = t.rampPoint; t.midPoint = t.midPoint; t.opacity = t.opacity;",
    );
    assert_eq!((resources(&s), undo_steps(&s)), (before, steps));
}

#[test]
fn a_swatch_takes_gradient_and_spot_colors_and_goes_back() {
    let (mut s, _) = doc();
    dawn(&mut s);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Plain", "color": "#336699"})).unwrap();
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.getByName('Plain'), c = new GradientColor(); c.gradient = d.gradients.getByName('Dawn');\
         w.color = c; vc.log(w.color.typename); vc.log(w.color.gradient.name); vc.log(w.color.gradient.gradientStops.length);\
         var asRamp = w.color.gradient, i = new SpotColor(); i.spot = d.spots.getByName('Ink'); i.tint = 40;\
         w.color = i; vc.log(w.color.spot.name); vc.log(w.color.tint); try { asRamp.type; } catch (e) { vc.log(e.message); }",
    );
    let want = [json!("GradientColor"), json!("Plain"), json!(3), json!("Ink"), json!(40), json!("Stale Gradient")];
    assert_eq!(out, want);
    assert_eq!(undo_steps(&s), steps + 1, "a run is one undo step");
    // The same colors again run no command.
    log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.getByName('Plain'), g = d.swatches.getByName('Dawn'), k = d.swatches.getByName('Ink');\
         w.color = w.color; g.color = g.color; k.color = k.color;",
    );
    assert_eq!(undo_steps(&s), steps + 1);
    let out = log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.getByName('Plain'), c = new RGBColor(); c.red = 51; w.color = c;\
         vc.log(w.color.typename); vc.log(w.color.red); w.color = new GradientColor(); vc.log(w.color.gradient.gradientStops.length);",
    );
    assert_eq!(out, vec![json!("RGBColor"), json!(51), json!(2)]);
    for (line, part) in [
        ("var c = new SpotColor(); c.spot = d.spots.getByName('Ink'); c.tint = 40; d.swatches.getByName('Ink').color = c;", "a tint of itself"),
        ("d.swatches[0].color = new GradientColor();", "is built in"),
        ("d.spots.getByName('Ink').color = new GradientColor();", "not available yet"),
        ("d.swatches.getByName('Ink').color = {typename: 'GradientColor', gradient: null};", "GradientColor.gradient is null"),
    ] {
        let e = failure(&mut s, &format!("var d = app.activeDocument; {line}"));
        assert!(e.contains(part), "{line}: {e}");
    }
}

#[test]
fn resource_objects_go_stale_after_remove_and_follow_renames() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var w = app.activeDocument.swatches.getByName('Black'); w.name = 'Ink'; vc.log(w.name);\
         var again = app.activeDocument.swatches.getByName('Ink'); vc.log(again.name);",
    );
    assert_eq!(out, vec![json!("Ink"), json!("Ink")]);
    let cases = [
        ("var w = app.activeDocument.swatches.getByName('Ink'); w.remove(); w.name;", "Stale Swatch"),
        ("var w = app.activeDocument.swatches.getByName('White'); w.remove(); w.typename;", "Stale Swatch"),
        ("var w = app.activeDocument.swatches.getByName('White'); vc.run('swatch.delete', {name: 'White'}); w.color;", "Stale Swatch"),
        (
            "var g = app.activeDocument.graphicStyles.getByName('Default Graphic Style'); vc.run('graphicStyle.rename', {name: g.name, to: 'X'}); g.name;",
            "Stale GraphicStyle",
        ),
        ("var w = app.activeDocument.swatches.getByName('Red'); w.remove(); app.activeDocument.swatches.add().name = 'Red'; w.name;", "Stale Swatch"),
        (
            "var w = app.activeDocument.swatches.getByName('Lime'); vc.run('swatch.delete', {name: 'Lime'}); vc.run('swatch.new', {name: 'Lime', color: '#00ff00'}); w.name;",
            "Stale Swatch",
        ),
        (
            "var w = app.activeDocument.swatches.getByName('Yellow'); vc.run('command.batch', {commands: [\
             {command: 'swatch.delete', params: {name: 'Yellow'}}, {command: 'swatch.new', params: {name: 'Yellow', color: '#ffff00'}}]}); w.name;",
            "Stale Swatch",
        ),
        (
            "var g = app.activeDocument.graphicStyles.getByName('Default Graphic Style'); vc.run('command.batch', {commands: [\
             {command: 'graphicStyle.rename', params: {name: g.name, to: 'X'}}, {command: 'graphicStyle.rename', params: {name: 'X', to: g.name}}]}); g.name;",
            "Stale GraphicStyle",
        ),
    ];
    for (script, message) in cases {
        let e = failure(&mut s, script);
        assert!(e.contains(message), "{script}: {e}");
    }
}

#[test]
fn a_spot_object_goes_stale_when_a_batch_makes_its_swatch_process_and_back() {
    let (mut s, _) = doc();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    let toggle = "vc.run('command.batch', {commands: [{command: 'swatch.edit', params: {name: 'Ink', spot: false}},\
                  {command: 'swatch.edit', params: {name: 'Ink', spot: true}}]});";
    let e = failure(&mut s, &format!("var p = app.activeDocument.spots.getByName('Ink'); {toggle} p.name;"));
    assert!(e.contains("Stale Spot"), "{e}");
    let out = log(&mut s, &format!("var w = app.activeDocument.swatches.getByName('Ink'); {toggle} vc.log(w.name);"));
    assert_eq!(out, vec![json!("Ink")], "the swatch object stays live");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn action_steps_finalize_resource_removals_before_the_next_step() {
    let (mut s, _) = doc();
    s.execute("dataset.new", &json!({"name": "Row"})).unwrap();
    let actions = json!([{"set": "Set", "name": "Replace", "steps": [
        {"command": "action.batch", "params": {"source": "datasets", "commands": [
            {"command": "swatch.delete", "params": {"name": "Yellow"}},
            {"command": "swatch.new", "params": {"name": "Yellow", "color": "#ffff00"}}
        ]}},
        {"command": "select.none"}
    ]}]);
    let source = "var w = app.activeDocument.swatches.getByName('Yellow'); app.doScript('Replace', 'Set');\
                  try { vc.log(w.name); } catch (e) { vc.log(e.message); }\
                  vc.log(app.activeDocument.swatches.getByName('Yellow').name);";
    let r = s.execute("script.run", &json!({"source": source, "name": "t.js", "actions": actions})).unwrap();
    let out = r["log"].as_array().unwrap();
    assert!(out[0].as_str().unwrap().contains("Stale Swatch"), "{r}");
    assert_eq!(out[1], json!("Yellow"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_dataset_row_keeps_restored_resource_handles_live() {
    for change in ["{command: 'swatch.delete', params: {name: 'Yellow'}}", "{command: 'swatch.edit', params: {name: 'Yellow', newName: 'Ink'}}"] {
        let (mut s, _) = doc();
        s.execute("dataset.new", &json!({"name": "Row"})).unwrap();
        let out = log(
            &mut s,
            &format!(
                "var w = app.activeDocument.swatches.getByName('Yellow');\
                 var r = vc.run('action.batch', {{source: 'datasets', commands: [{change},\
                 {{command: 'swatch.edit', params: {{name: 'No such swatch', color: '#000000'}}}}]}});\
                 vc.log(r.failed); vc.log(w.name);"
            ),
        );
        assert_eq!(out, vec![json!(1), json!("Yellow")], "{change}");
    }
}

#[test]
fn the_artwork_symbol_class_leaves_the_built_in_symbol() {
    let (mut s, _) = doc();
    // A `.js` file runs as ECMAScript 2015, which has the built-in `Symbol`.
    let dir = std::env::temp_dir().join(format!("vc-script-symbol-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.js");
    std::fs::write(
        &path,
        "var d = app.activeDocument, m = d.symbols.add(d.pathItems[0]);\
         vc.log(typeof Symbol()); vc.log(typeof Symbol.iterator); vc.log(m.typename); vc.log(d.symbols.getByName(m.name).typename);",
    )
    .unwrap();
    let r = s.execute("script.run", &json!({"path": path.to_string_lossy()}));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(r.unwrap()["log"], json!(["symbol", "symbol", "Symbol", "Symbol"]));
}

#[test]
fn hostile_names_and_values_are_refused_without_change() {
    let (mut s, _) = doc();
    let before = resources(&s);
    let steps = undo_steps(&s);
    let long = "x".repeat(1025);
    let cases = [
        ("app.activeDocument.swatches.getByName('Black').name = 'a\\u0007b';".to_string(), "control characters"),
        ("app.activeDocument.swatches.getByName('Black').name = '   ';".to_string(), "cannot be empty"),
        (format!("app.activeDocument.swatches.getByName('Black').name = '{long}';"), "longer than 1024 bytes"),
        ("app.activeDocument.swatches.getByName('Black').name = 7;".to_string(), "must be a string"),
        ("app.activeDocument.swatches.getByName('Black').name = 'White';".to_string(), "already exists"),
        ("var d = app.activeDocument, p = d.spots.add(); p.name = 'Black';".to_string(), "a swatch or color group named Black already exists"),
        (
            "var d = app.activeDocument; d.swatchGroups.add().name = 'Mine'; d.swatches.getByName('White').name = 'Mine';".to_string(),
            "a swatch or color group named Mine already exists",
        ),
        ("app.activeDocument.swatches.getByName('Black').color = new NoColor();".to_string(), "cannot be NoColor"),
        ("app.activeDocument.swatches.getByName('Black').color = {typename: 'RGBColor', red: 300};".to_string(), "from 0 to 255"),
        ("app.activeDocument.swatches.getByName('nope');".to_string(), "Not found"),
        ("app.activeDocument.swatches.index({});".to_string(), "name or an index"),
        ("app.activeDocument.symbols.add(app.activeDocument);".to_string(), "not a page item"),
        ("app.activeDocument.symbols.add(app.activeDocument.pageItems[0], 'SymbolRegistrationPoint.NOPE');".to_string(), "SymbolRegistrationPoint"),
        ("app.activeDocument.symbolItems.add(app.activeDocument.swatches[2]);".to_string(), "not a Symbol"),
        ("app.activeDocument.graphicStyles[0].applyTo([app.activeDocument.pageItems[0]]);".to_string(), "one page item"),
    ];
    for (script, message) in &cases {
        let e = failure(&mut s, script);
        assert!(e.contains(message), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn spots_keep_their_kind_and_their_color_space() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, p = d.spots.add(); p.name = 'Pea'; p.colorType = ColorModel.SPOT;\
         var c = new RGBColor(); c.red = 90; c.green = 200; c.blue = 30; p.color = c;\
         vc.log(d.spots.length); vc.log(p.typename); vc.log(p.colorType); vc.log(p.spotKind); vc.log(p.getInternalColor());\
         var w = d.swatches.getByName('Pea').color; vc.log(w.typename); vc.log(w.spot.name); vc.log(w.tint);",
    );
    assert_eq!(
        out,
        vec![
            json!(2),
            json!("Spot"),
            json!("ColorModel.SPOT"),
            json!("SpotColorKind.SPOTRGB"),
            json!([90, 200, 30]),
            json!("SpotColor"),
            json!("Pea"),
            json!(100)
        ]
    );
    let before = resources(&s);
    for (script, message) in [
        ("var p = app.activeDocument.spots.getByName('Pea'); p.color = new GrayColor();", "must be an RGBColor, a CMYKColor or a LabColor"),
        ("app.activeDocument.spots.getByName('Pea').colorType = ColorModel.PROCESS;", "stays a spot color"),
        ("app.activeDocument.spots.getByName('Pea').colorType = 3;", "ColorModel value"),
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains(message), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
    log(&mut s, "var p = app.activeDocument.spots.getByName('Pea'); var l = new LabColor(); l.l = 50; p.color = l;");
    assert_eq!(log(&mut s, "vc.log(app.activeDocument.spots.getByName('Pea').spotKind);"), vec![json!("SpotColorKind.SPOTLAB")]);
    log(&mut s, "app.activeDocument.spots.removeAll();");
    assert!(!swatch_names(&mut s).contains(&"Pea".to_string()));
}

#[test]
fn a_spot_takes_a_cmyk_color_in_an_rgb_document() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var p = app.activeDocument.spots.add(); p.name = 'Pea'; var c = new CMYKColor(); c.cyan = 35; c.yellow = 50; p.color = c;\
         var q = app.activeDocument.spots.getByName('Pea'); vc.log(q.color.typename); vc.log([q.color.cyan, q.color.yellow]); vc.log(q.spotKind);",
    );
    assert_eq!(out, vec![json!("CMYKColor"), json!([35, 50]), json!("SpotColorKind.SPOTCMYK")]);
    let d = &s.active().unwrap().doc;
    let cmyk =
        matches!(d.swatch("Pea").map(|w| &w.paint), Some(vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Cmyk { .. }, .. }));
    assert!(cmyk, "the spot keeps its CMYK color in the RGB document");
    let steps = undo_steps(&s);
    log(&mut s, "var p = app.activeDocument.spots.getByName('Pea'); p.color = p.color;");
    assert_eq!(undo_steps(&s), steps, "assigning the color the spot has records no step");
}

#[test]
fn a_spot_keeps_an_rgb_color_in_a_cmyk_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 80, "m": 40, "y": 0, "k": 0}, "spot": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Leaf", "color": {"c": 60, "m": 0, "y": 90, "k": 10}})).unwrap();
    let rgb = |s: &Session, name: &str| {
        matches!(
            s.active().unwrap().doc.swatch(name).map(|w| &w.paint),
            Some(vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. })
        )
    };
    let assign = |what: &str| format!("var c = new RGBColor(); c.red = 200; c.green = 60; c.blue = 20; {what}.color = c;");
    for (what, name) in [("app.activeDocument.spots.getByName('Pea')", "Pea"), ("app.activeDocument.swatches.getByName('Ink')", "Ink")] {
        if name == "Pea" {
            log(&mut s, "app.activeDocument.spots.add().name = 'Pea';");
        }
        let out = log(&mut s, &format!("{} var q = app.activeDocument.spots.getByName('{name}').color; vc.log([q.typename, q.red]);", assign(what)));
        assert_eq!(out, vec![json!(["RGBColor", 200])], "{what}");
        assert!(rgb(&s, name), "{name} keeps its RGB color in the CMYK document");
        let kind = log(&mut s, &format!("vc.log(app.activeDocument.spots.getByName('{name}').spotKind);"));
        assert_eq!(kind, vec![json!("SpotColorKind.SPOTRGB")], "{name}");
        let steps = undo_steps(&s);
        log(&mut s, &assign(what));
        assert_eq!(undo_steps(&s), steps, "assigning {name} the color it has records no step");
    }
    let what = "app.activeDocument.swatches.getByName('Leaf')";
    let paint = |s: &Session| s.active().unwrap().doc.swatch("Leaf").map(|w| w.paint.clone());
    let before = paint(&s);
    let steps = undo_steps(&s);
    log(&mut s, &assign(what));
    assert!(!rgb(&s, "Leaf"), "a process swatch stores the RGB color as CMYK in the CMYK document");
    assert_ne!(paint(&s), before, "the first assignment changes Leaf");
    assert!(
        matches!(paint(&s), Some(vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Cmyk { .. }, .. })),
        "Leaf holds a CMYK color"
    );
    assert_eq!(undo_steps(&s), steps + 1, "the first assignment records one step");
    let steps = undo_steps(&s);
    log(&mut s, &assign(what));
    assert_eq!(undo_steps(&s), steps, "assigning Leaf the RGB color it was given records no step");
}

#[test]
fn a_process_swatch_that_kept_an_rgb_color_takes_it_back_without_a_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Sky", "color": "#3080c0", "keepModel": true})).unwrap();
    let paint = |s: &Session| s.active().unwrap().doc.swatch("Sky").map(|w| w.paint.clone());
    let rgb = matches!(paint(&s), Some(vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. }));
    assert!(rgb, "the process swatch holds an RGB color in the CMYK document");
    let before = paint(&s);
    let steps = undo_steps(&s);
    log(&mut s, "var w = app.activeDocument.swatches.getByName('Sky'); w.color = w.color;");
    assert_eq!(paint(&s), before, "the swatch keeps its RGB color");
    assert_eq!(undo_steps(&s), steps, "assigning the swatch its own color records no step");
}

#[test]
fn spots_list_registration_and_keep_it() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, r = d.spots.getByName('[Registration]'); vc.log(r.typename); vc.log(r.colorType);\
         vc.log(d.spots[0].name); vc.log(d.spots.length); r.colorType = ColorModel.REGISTRATION;\
         vc.log(d.swatches.getByName('[Registration]').color.spot.name);",
    );
    assert_eq!(out, vec![json!("Spot"), json!("ColorModel.REGISTRATION"), json!("[Registration]"), json!(1), json!("[Registration]")]);
    let before = resources(&s);
    let steps = undo_steps(&s);
    for script in [
        "app.activeDocument.spots.getByName('[Registration]').name = 'R';",
        "app.activeDocument.spots.getByName('[Registration]').remove();",
        "app.activeDocument.spots.getByName('[Registration]').color = new CMYKColor();",
        "app.activeDocument.spots.getByName('[Registration]').colorType = ColorModel.SPOT;",
    ] {
        assert!(failure(&mut s, script).contains("is built in"), "{script}");
    }
    log(&mut s, "app.activeDocument.spots.removeAll();");
    assert_eq!(resources(&s), before);
    assert_eq!(undo_steps(&s), steps, "removeAll with only Registration left records no step");
    assert_eq!(log(&mut s, "vc.log(app.activeDocument.spots.length);"), vec![json!(1)]);
}

#[test]
fn a_tint_of_a_spot_reads_as_that_spot_at_the_tint() {
    let (mut s, _) = doc();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#204080", "spot": true})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let tint = s.execute("swatch.new", &json!({"tint": 40})).unwrap()["name"].as_str().unwrap().to_string();
    let out = log(
        &mut s,
        &format!("var c = app.activeDocument.swatches.getByName('{tint}').color; vc.log(c.typename); vc.log(c.spot.name); vc.log(c.tint);"),
    );
    assert_eq!(out, vec![json!("SpotColor"), json!("Ink"), json!(40)]);
}

#[test]
fn spots_add_converts_the_fill_to_the_document_color_space() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    let rgb = matches!(s.new_art().fill_paint(), vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. });
    assert!(rgb, "the current fill is RGB in a CMYK document");
    let out = log(&mut s, "var p = app.activeDocument.spots.add(); vc.log(p.spotKind); vc.log(p.color.typename);");
    assert_eq!(out, vec![json!("SpotColorKind.SPOTCMYK"), json!("CMYKColor")]);
}

#[test]
fn spots_add_converts_a_cmyk_or_gray_fill_in_an_rgb_document() {
    for fill in [json!({"c": 0, "m": 100, "y": 100, "k": 0}), json!({"gray": 40})] {
        let (mut s, _) = doc();
        s.execute("paint.setFill", &json!({"color": fill})).unwrap();
        let rgb = matches!(s.new_art().fill_paint(), vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. });
        assert!(!rgb, "the current fill {fill} is not RGB in an RGB document");
        let out = log(
            &mut s,
            "var p = app.activeDocument.spots.add(); vc.log(p.spotKind); vc.log(p.color.typename); p.color = p.color; vc.log(p.name == '');",
        );
        assert_eq!(out, vec![json!("SpotColorKind.SPOTRGB"), json!("RGBColor"), json!(false)], "{fill}");
    }
}

#[test]
fn color_groups_hold_solid_swatches_only() {
    let (mut s, _) = doc();
    s.execute(
        "swatch.new",
        &json!({"name": "Ramp", "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]}}),
    )
    .unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.swatchGroups.add(); g.name = 'Script Group';\
         g.addSwatch(d.swatches.getByName('Black')); g.addSwatch(d.swatches.getByName('Black'));\
         var all = g.getAllSwatches(); vc.log(all.length); vc.log(all[0].name); vc.log(d.swatchGroups.getByName('Script Group').typename);",
    );
    assert_eq!(out, vec![json!(1), json!("Black"), json!("SwatchGroup")]);
    let before = resources(&s);
    for (script, message) in [
        ("var d = app.activeDocument; d.swatchGroups.getByName('Script Group').addSwatch(d.swatches.getByName('Ramp'));", "solid colors only"),
        ("var d = app.activeDocument; d.swatchGroups.getByName('Script Group').addSwatch(d.swatches[0]);", "is built in"),
        ("var d = app.activeDocument; d.swatchGroups.getByName('Script Group').addSpot(d.swatches.getByName('Black'));", "not a Spot"),
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains(message), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.swatchGroups.getByName('Script Group'), b = g.getAllSwatches()[0];\
         g.removeAll(); vc.log(g.getAllSwatches().length); try { b.name; } catch (e) { vc.log(String(e.message)); }\
         g.remove(); try { g.name; } catch (e) { vc.log(String(e.message)); }",
    );
    assert_eq!(out, vec![json!(0), json!("Stale Swatch"), json!("Stale SwatchGroup")]);
}

#[test]
fn symbols_add_keeps_the_source_and_instances_follow_their_symbol() {
    let (mut s, a) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, n = d.pageItems.length, sym = d.symbols.add(d.pageItems[0], SymbolRegistrationPoint.SYMBOLTOPLEFTPOINT);\
         vc.log(d.pageItems.length === n); vc.log(sym.typename); vc.log(d.symbols.length);\
         sym.name = 'Mark'; var copy = sym.duplicate(); vc.log(copy.name);\
         var inst = d.symbolItems.add(sym); vc.log(inst.typename); vc.log(inst.symbol.name); vc.log(d.symbolItems.length);\
         inst.symbol = copy; vc.log(inst.symbol.name); vc.log(d.selection.length === 0);",
    );
    assert_eq!(
        out,
        vec![
            json!(true),
            json!("Symbol"),
            json!(1),
            json!("Mark copy"),
            json!("SymbolItem"),
            json!("Mark"),
            json!(1),
            json!("Mark copy"),
            json!(true)
        ]
    );
    assert!(s.active().unwrap().doc.node(a).is_some(), "the source art stays");
    let l = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!(l["symbols"][0]["registration"], json!(0));
    let steps = undo_steps(&s);
    log(&mut s, "var d = app.activeDocument; d.symbolItems.removeAll(); vc.log(d.symbols.length);");
    assert_eq!(undo_steps(&s), steps + 1);
    let out = log(
        &mut s,
        "var d = app.activeDocument, sym = d.symbols[0]; d.symbols.removeAll(); vc.log(d.symbols.length); try { sym.name; } catch (e) { vc.log(String(e.message)); }",
    );
    assert_eq!(out, vec![json!(0), json!("Stale Symbol")]);
}

/// The `symbolItems` of a layer and of a group list the instances directly in them, topmost first,
/// and `add()` puts an instance on top of the contents without changing the current layer.
#[test]
fn a_layers_and_a_groups_symbol_items_are_the_instances_directly_in_them() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, sym = d.symbols.add(d.pageItems[0]), L = d.layers[0], g = L.groupItems.add();\
         var top = d.layers.add(); top.name = 'Top';\
         var one = L.symbolItems.add(sym); one.name = 'one'; var two = L.symbolItems.add(sym); two.name = 'two';\
         var inner = g.symbolItems.add(sym); inner.name = 'one';\
         vc.log([L.symbolItems.length, g.symbolItems.length, top.symbolItems.length, d.symbolItems.length]);\
         vc.log([L.pageItems[0].name, L.pageItems[1].name, inner.parent.typename, d.activeLayer.name]);\
         vc.log([L.symbolItems.typename, L.symbolItems.parent.typename, g.symbolItems.parent.typename]);\
         var S = L.symbolItems;\
         vc.log([S[0] === two, S[1] === one, S[2] === undefined, S.index(1) === one, S.getByName('one') === one, S['one'] === one,\
                 'three' in S, g.symbolItems.getByName('one') === inner]);\
         S.removeAll(); vc.log([L.symbolItems.length, g.symbolItems.length, d.symbolItems.length, L.pageItems.length]);",
    );
    assert_eq!(out[0], json!([2, 1, 0, 3]));
    assert_eq!(out[1], json!(["two", "one", "GroupItem", "Top"]));
    assert_eq!(out[2], json!(["SymbolItems", "Layer", "GroupItem"]));
    assert_eq!(out[3], json!([true, true, true, true, true, true, false, true]));
    // `removeAll()` leaves the group with its instance and the rectangle.
    assert_eq!(out[4], json!([0, 1, 1, 2]));
}

/// `add()` on a group's `symbolItems` is one undo step and keeps the selection.
#[test]
fn a_groups_symbol_items_add_is_one_undo_step() {
    let (mut s, a) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]); d.layers[0].groupItems.add().name = 'G'; d.layers.add();");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let (before, steps) = (resources(&s), undo_steps(&s));
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.groupItems[0]; g.symbolItems.add(d.symbols[0]); vc.log(g.symbolItems.length); vc.log(d.selection.length);",
    );
    assert_eq!(out, [json!(1), json!(1)]);
    assert_eq!(s.active().unwrap().selection.objects, [a]);
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(resources(&s), before);
}

/// In Draw Behind, `symbol.place` with `parent` puts the instance on top of the group's contents;
/// without it, the instance goes directly below the selected object.
#[test]
fn symbol_place_with_a_parent_ignores_draw_behind() {
    let (mut s, _) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]);");
    let (a, b) = (rect(&mut s, 200.0, 20.0, 30.0, 40.0), rect(&mut s, 250.0, 20.0, 30.0, 40.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let mut place = |params: Value| {
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        let id = NodeId(s.execute("symbol.place", &params).unwrap()["id"].as_u64().unwrap());
        let members = s.active().unwrap().doc.node(NodeId(group)).unwrap().children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
        (id, members)
    };
    let (top, members) = place(json!({"parent": group}));
    assert_eq!(members, [a, b, top]);
    let (below, members) = place(json!({}));
    assert_eq!(members, [below, a, b, top]);
}

/// A locked or hidden layer, a group in one, a Live Paint group, a deleted group and a symbol of
/// another document make no instance, and the document stays as it was. Every command that makes one
/// object with a `parent` refuses as `parent` each kind of group that makes its art from a source of
/// its own, and changes nothing.
#[test]
fn symbol_items_of_a_layer_or_group_that_takes_no_art_make_nothing() {
    let (mut s, _) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]); d.layers[0].groupItems.add().name = 'G';");
    let lid = s.active().unwrap().doc.layers[0].id;
    let add = "var d = app.activeDocument, sym = d.symbols[0], m = [];\
               try { d.layers[0].symbolItems.add(sym); } catch (e) { m.push(e.message); }\
               try { d.groupItems.getByName('G').symbolItems.add(sym); } catch (e) { m.push(e.message); }\
               vc.log(m); vc.log(d.symbolItems.length);";
    let says = "the layer or group is hidden or locked";
    for (refused, allowed) in [(json!({"locked": true}), json!({"locked": false})), (json!({"visible": false}), json!({"visible": true}))] {
        let with_id = |v: &Value| {
            let mut v = v.clone();
            v["id"] = json!(lid.0);
            v
        };
        s.execute("layer.setProps", &with_id(&refused)).unwrap();
        let before = resources(&s);
        assert_eq!(log(&mut s, add), [json!([says, says]), json!(0)], "{refused}");
        assert_eq!(resources(&s), before, "{refused}");
        s.execute("layer.setProps", &with_id(&allowed)).unwrap();
    }
    let gone = "var d = app.activeDocument, g = d.groupItems.getByName('G'), S = g.symbolItems, m = []; g.remove();\
                try { S.length; } catch (e) { m.push(e.message); } try { S.typename; } catch (e) { m.push(e.message); }\
                try { S.add(d.symbols[0]); } catch (e) { m.push(e.message); } vc.log(m); vc.log(d.symbolItems.length);";
    assert_eq!(log(&mut s, gone), [json!(["Stale page item", "Stale page item", "Stale page item"]), json!(0)]);
    let (x, y) = (rect(&mut s, 100.0, 100.0, 50.0, 50.0), rect(&mut s, 120.0, 120.0, 50.0, 50.0));
    s.execute("select.set", &json!({"ids": [x.0, y.0]})).unwrap();
    s.execute("livePaint.make", &json!({})).unwrap();
    let before = resources(&s);
    let e = failure(&mut s, "var d = app.activeDocument; d.groupItems[0].symbolItems.add(d.symbols[0]);");
    assert!(e.contains("Live Paint group"), "{e}");
    assert_eq!(resources(&s), before);
    // The groups that make their art from a source of their own, and groups inside them.
    let paint = s.active().unwrap().doc.layers[0].children().unwrap().last().unwrap().id.0;
    let (a, b) = (rect(&mut s, 200.0, 20.0, 30.0, 40.0), rect(&mut s, 220.0, 20.0, 30.0, 40.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let shaper = s.execute("shaper.scribble", &json!({"points": [[215, 40], [240, 40]]})).unwrap()["id"].as_u64().unwrap();
    let (a, b) = (rect(&mut s, 300.0, 20.0, 30.0, 40.0), rect(&mut s, 320.0, 20.0, 30.0, 40.0));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let member = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [member, b.0]})).unwrap();
    let shape = s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let graph = json!({"type": "column", "x": 100, "y": 200, "width": 300, "height": 200, "csv": ",2024\nQ1,3\nQ2,5"});
    let graph = NodeId(s.execute("graph.create", &graph).unwrap()["id"].as_u64().unwrap());
    let art = s.active().unwrap().doc.node(graph).unwrap().children().unwrap();
    let series = art.iter().find(|n| matches!(n.kind, NodeKind::Group { .. })).unwrap().id.0;
    let dimension = s.execute("dimension.create", &json!({"a": [20, 250], "b": [120, 250]})).unwrap()["id"].as_u64().unwrap();
    let flare = s.execute("shape.flare", &json!({"cx": 60, "cy": 220, "diameter": 20})).unwrap()["id"].as_u64().unwrap();
    let (path, bead) = (rect(&mut s, 20.0, 150.0, 60.0, 40.0), rect(&mut s, 150.0, 150.0, 8.0, 8.0));
    let beads = s.execute("object.objectsOnPath.attach", &json!({"path": path.0, "ids": [bead.0]})).unwrap()["id"].as_u64().unwrap();
    let layer = s.active().unwrap().doc.layers[0].id;
    let generated = s.execute("object.newGroup", &json!({"parent": layer.0})).unwrap()["id"].as_u64().unwrap();
    s.edit("Generated Art", |d, _| {
        let settings = vectorcraft_doc::generated::GeneratedArt::new("test.plugin", "Test", serde_json::Map::new());
        d.node_mut(NodeId(generated)).unwrap().extras_mut().generated = Some(Box::new(settings));
        Ok(())
    })
    .unwrap();
    // A black disc on white, traced.
    let disc = vectorcraft_trace::Raster::from_fn(60, 60, |x, y| {
        let (dx, dy) = (f64::from(x) + 0.5 - 30.0, f64::from(y) + 0.5 - 30.0);
        if dx * dx + dy * dy <= 400.0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
    });
    let disc = vectorcraft_format::base64_encode(&disc.encode_png());
    let image = s.execute("file.place", &json!({"name": "disc.png", "dataBase64": disc})).unwrap()["ids"][0].clone();
    let tracing = s.execute("imageTrace.make", &json!({"id": image})).unwrap()["id"].as_u64().unwrap();
    let free = rect(&mut s, 350.0, 250.0, 20.0, 20.0);
    let (before, steps) = (resources(&s), undo_steps(&s));
    for (parent, says) in [
        (tracing, "is an Image Trace object"),
        (dimension, "is a dimension"),
        (flare, "is a flare"),
        (beads, "is an Objects on Path group"),
        (generated, "is a plug-in's generated art"),
        (paint, "is a Live Paint group"),
        (shaper, "is a Shaper group"),
        (shape, "is a compound shape"),
        (member, "is inside a compound shape"),
        (series, "is inside a graph"),
    ] {
        for (cmd, params) in [
            ("symbol.place", json!({"parent": parent})),
            ("object.newGroup", json!({"parent": parent})),
            ("text.create", json!({"x": 5, "y": 5, "text": "a", "parent": parent})),
            ("text.createInPath", json!({"path": free.0, "mode": "area", "parent": parent})),
            ("text.createInPath", json!({"path": free.0, "mode": "onPath", "parent": parent})),
            ("shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9, "parent": parent})),
            ("shape.ellipse", json!({"x": 0, "y": 0, "width": 9, "height": 9, "parent": parent})),
            ("shape.polygon", json!({"cx": 9, "cy": 9, "radius": 5, "parent": parent})),
            ("shape.star", json!({"cx": 9, "cy": 9, "radius1": 5, "parent": parent})),
            ("path.create", json!({"d": "M0 0 L9 0 L9 9 Z", "parent": parent})),
        ] {
            let e = s.execute(cmd, &params).unwrap_err().to_string();
            assert!(e.contains(says), "{cmd}, {says}: {e}");
            assert_eq!(resources(&s), before, "{cmd}, {says}");
            assert_eq!(undo_steps(&s), steps, "{cmd}, {says}");
        }
    }
    // `add()` of such a group's `placedItems` and `symbolItems` refuses it too, before a file is
    // given.
    let groups = [
        (dimension, "is a dimension"),
        (flare, "is a flare"),
        (beads, "is an Objects on Path group"),
        (generated, "is a plug-in's generated art"),
        (paint, "a Live Paint group"),
        (shaper, "is a Shaper group"),
        (shape, "is a compound shape"),
        (member, "is inside a compound shape"),
        (series, "is inside a graph"),
    ];
    // A Live Paint group stays one when a command renames it.
    s.execute("object.setProps", &json!({"id": paint, "name": "a Live Paint group"})).unwrap();
    s.edit("Names", |d, _| {
        for (id, says) in groups.into_iter().filter(|(id, _)| *id != paint) {
            d.node_mut(NodeId(id)).unwrap().name = Some(says.into());
        }
        Ok(())
    })
    .unwrap();
    let (before, steps) = (resources(&s), undo_steps(&s));
    for (_, says) in groups {
        let script = format!(
            "var d = app.activeDocument, g = d.groupItems.getByName({}), m = [];\
             try {{ g.placedItems.add(); m.push('made'); }} catch (e) {{ m.push(e.message); }}\
             try {{ g.symbolItems.add(d.symbols[0]); m.push('made'); }} catch (e) {{ m.push(e.message); }} vc.log(m);",
            json!(says)
        );
        let out = log(&mut s, &script);
        let refused = out[0].as_array().unwrap();
        assert!(refused.len() == 2 && refused.iter().all(|m| m.as_str().unwrap().contains(says)), "{says}: {out:?}");
        assert_eq!((resources(&s), undo_steps(&s)), (before.clone(), steps), "{says}");
    }
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let before = resources(&s);
    let e = failure(&mut s, "app.documents[0].layers[0].symbolItems.add(app.documents[1].symbols[0]);");
    assert!(e.contains("Cross-document"), "{e}");
    assert_eq!(resources(&s), before);
}

#[test]
fn resources_refuse_objects_of_another_document() {
    let (mut s, _) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]);");
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let before = resources(&s);
    // `app.documents` lists the active document, the new one, first: the document with the symbol
    // is `documents[1]`.
    for script in [
        "var a = app.documents[1], b = app.documents[0]; b.symbolItems.add(a.symbols[0]);",
        "var a = app.documents[1], b = app.documents[0]; a.graphicStyles[0].applyTo(b.pageItems[0]);",
        "var a = app.documents[1], b = app.documents[0]; b.swatchGroups.add().addSwatch(a.swatches.getByName('Black'));",
        "var a = app.documents[1], b = app.documents[0]; a.symbols.add(b.pageItems[0]);",
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains("Cross-document"), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
}

#[test]
fn graphic_styles_apply_replaces_and_merge_adds() {
    let (mut s, a) = doc();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Red"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let b = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    s.execute("select.none", &json!({})).unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, g = d.graphicStyles.getByName('Red'); vc.log(g.typename); vc.log(d.graphicStyles.typename);\
         g.applyTo(d.pageItems[0]);",
    );
    assert_eq!(out, vec![json!("GraphicStyle"), json!("GraphicStyles")]);
    let id = s.active().unwrap().doc.graphic_style("Red").unwrap().id;
    let n = s.active().unwrap().doc.node(b).unwrap().clone();
    assert_eq!(n.extras().graphic_style, Some(id));
    let fills = n.appearance.items.len();
    log(&mut s, "var d = app.activeDocument; d.graphicStyles.getByName('Red').mergeTo(d.pageItems[0]);");
    let n = s.active().unwrap().doc.node(b).unwrap().clone();
    assert!(n.appearance.items.len() > fills, "merge adds the style's rows");
    assert_eq!(n.extras().graphic_style, None);
    let before = resources(&s);
    for script in [
        "app.activeDocument.graphicStyles.getByName('Default Graphic Style').name = 'Plain';",
        "app.activeDocument.graphicStyles.getByName('Default Graphic Style').remove();",
    ] {
        let e = failure(&mut s, script);
        assert!(e.contains("is built in"), "{script}: {e}");
    }
    assert_eq!(resources(&s), before);
    log(&mut s, "app.activeDocument.graphicStyles.removeAll();");
    let left: Vec<String> = s.active().unwrap().doc.graphic_styles.iter().map(|g| g.name.clone()).collect();
    assert_eq!(left, vec![crate::doc::DEFAULT_GRAPHIC_STYLE.to_string()]);
}

/// A style from a library can have spaces around its name; setting the name a script read from it changes nothing.
#[test]
fn a_graphic_style_given_its_own_name_keeps_the_spaces_around_it() {
    let (mut s, _) = doc();
    let style = crate::doc::GraphicStyle::new(" X ", Default::default());
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).graphic_styles.push(style);
    let (before, steps) = (resources(&s), undo_steps(&s));
    let out = log(&mut s, "var g = app.activeDocument.graphicStyles.getByName(' X '); g.name = g.name; vc.log(g.name);");
    assert_eq!(out, vec![json!(" X ")]);
    assert_eq!((resources(&s), undo_steps(&s)), (before, steps));
}

/// A collection of swatches, spots, color groups, symbols, symbol instances, graphic styles or
/// brushes read with a name gives what `getByName` gives, and a name nothing has throws as it does,
/// read or assigned, and is not `in` the collection.
#[test]
fn resource_collections_read_with_a_name_give_the_named_resource() {
    let (mut s, _) = doc();
    log(
        &mut s,
        "var d = app.activeDocument; d.swatches.add().name = 'Ink'; d.spots.add().name = 'Pea'; d.swatchGroups.add().name = 'Set';\
         d.symbols.add(d.pageItems[0]).name = 'Mark'; d.symbolItems.add(d.symbols[0]).name = 'Stamp';",
    );
    let before = resources(&s);
    let steps = undo_steps(&s);
    for list in ["swatches", "spots", "swatchGroups", "symbols", "symbolItems", "graphicStyles", "brushes"] {
        let out = log(
            &mut s,
            &format!(
                "var c = app.activeDocument.{list}, last = c[c.length - 1], n = last.name, m = [];\
                 vc.log([n.length > 0, c[n].name === n, c[n].typename === last.typename, c.getByName(n).name === n, n in c]);\
                 vc.log(['no such' in c, '' in c, '1.5' in c, c['1.5'] === undefined, c[c.length] === undefined, c['0'].name === c[0].name]);\
                 try {{ c['no such']; }} catch (e) {{ m.push(e.message); }}\
                 try {{ c['']; }} catch (e) {{ m.push(e.message); }}\
                 try {{ c['no such'] = 1; }} catch (e) {{ m.push(e.message); }}\
                 vc.log(m);"
            ),
        );
        assert_eq!(
            out,
            [json!([true, true, true, true, true]), json!([false, false, false, true, true, true]), json!(["Not found", "Not found", "Not found"])],
            "{list}"
        );
    }
    assert_eq!(resources(&s), before);
    assert_eq!(undo_steps(&s), steps);
}

/// `symbolItems` read with a name gives the topmost instance of that name, whatever characters the
/// name holds. The text of a number that is not an array index is looked up as a name, and an array
/// index is a position whatever the instances are named.
#[test]
fn symbol_items_read_with_a_name_give_the_topmost_instance_of_that_name() {
    let (mut s, _) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, c = d.symbolItems, k = d.symbols.add(d.pageItems[0]);\
         for (var i = 0; i < 5; i++) c.add(k);\
         var odd = 'a \"b\"/\\u00fc #1'; c[0].name = 'Twin'; c[1].name = 'Twin'; c[2].name = '-1'; c[3].name = '0'; c[4].name = odd;\
         vc.log([c['Twin'] === c[0], c['Twin'] === c.getByName('Twin'), c[odd] === c[4], odd in c, 'twin' in c]);\
         vc.log([c['-1'] === c[2], c[-1] === c[2], '-1' in c, c['0'] === c[0], c.getByName('0') === c[3], c[5] === undefined]);\
         c['Twin'].name = 'Top'; vc.log([c[0].name, c['Twin'] === c[1]]);\
         var m = ''; try { c.index(-1); } catch (e) { m = e.message; } vc.log(m);",
    );
    assert_eq!(out, [json!([true, true, true, true, false]), json!([true, true, true, true, true, true]), json!(["Top", true]), json!("Not found")]);
}

/// `symbolItems.removeAll()` deletes nothing when an instance is on a locked artboard, is hidden or
/// locked, or is in a hidden or locked layer, and deletes them all in one step otherwise.
#[test]
fn removing_every_symbol_item_refuses_locked_artboards_layers_and_instances() {
    let (mut s, a) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]).name = 'Mark';");
    let mut ids = vec![];
    for x in [100.0, 200.0] {
        ids.push(NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": x, "y": 100.0})).unwrap()["id"].as_u64().unwrap()));
    }
    let (layer, second) = (s.active().unwrap().doc.layers[0].id, ids[1]);
    type Set = fn(&mut Document, NodeId, NodeId, bool);
    let both = format!("cannot delete hidden or locked symbol instances: {}, {}", ids[1].0, ids[0].0);
    let one = format!("cannot delete hidden or locked symbol instances: {}", second.0);
    let cases: [(&str, Set, String); 5] = [
        (
            "locked artboard",
            |d, _, _, on| d.artboards[0].locked = on,
            format!("cannot delete objects on a locked artboard: {}, {}", ids[1].0, ids[0].0),
        ),
        ("locked layer", |d, l, _, on| d.node_mut(l).unwrap().locked = on, both.clone()),
        ("hidden layer", |d, l, _, on| d.node_mut(l).unwrap().visible = !on, both),
        ("locked instance", |d, _, i, on| d.node_mut(i).unwrap().locked = on, one.clone()),
        ("hidden instance", |d, _, i, on| d.node_mut(i).unwrap().visible = !on, one),
    ];
    for (what, set, message) in cases {
        let put = |s: &mut Session, on: bool| {
            s.edit(what, |d, _| {
                set(d, layer, second, on);
                Ok(())
            })
            .unwrap();
        };
        put(&mut s, true);
        let (before, steps) = (resources(&s), undo_steps(&s));
        let e = failure(&mut s, "app.activeDocument.symbolItems.removeAll();");
        assert!(e.contains(&message), "{what}: {e}");
        assert_eq!(resources(&s), before, "{what}");
        assert_eq!(undo_steps(&s), steps, "{what}");
        put(&mut s, false);
    }
    let steps = undo_steps(&s);
    let out =
        log(&mut s, "var d = app.activeDocument; d.symbolItems.removeAll(); vc.log([d.symbolItems.length, d.symbols.length, d.pageItems.length]);");
    assert_eq!(out, [json!([0, 1, 1])]);
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(s.active().unwrap().doc.node(a).is_some());
}

/// `symbolItems.removeAll()` releases the mask of a clip group whose clipping path is an instance, so
/// the art above it is not made the clipping path.
#[test]
fn removing_every_symbol_item_releases_the_mask_of_a_clipping_instance() {
    let (mut s, a) = doc();
    log(&mut s, "var d = app.activeDocument; d.symbols.add(d.pageItems[0]).name = 'Mark';");
    let instance = NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": 100.0, "y": 100.0})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, instance.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let g = s.active().unwrap().doc.parent_of(instance).unwrap();
    s.edit("Clip", |d, _| {
        d.move_node(instance, Some(g), 0)?;
        d.node_mut(g).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    log(&mut s, "app.activeDocument.symbolItems.removeAll();");
    let group = s.active().unwrap().doc.node(g).unwrap();
    assert!(!group.clips(), "the mask is released");
    assert_eq!(group.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [a]);
    assert_eq!(undo_steps(&s), steps + 1);
}

/// A style, a brush and a new symbol for an instance leave art on a locked artboard as it is.
#[test]
fn resources_are_not_applied_to_art_on_a_locked_artboard() {
    let (mut s, a) = doc();
    log(
        &mut s,
        "var d = app.activeDocument, one = d.symbols.add(d.pageItems[0]); one.name = 'one'; one.duplicate().name = 'two'; d.symbolItems.add(one);",
    );
    s.execute("graphicStyle.new", &json!({"name": "Style", "id": a.0})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let (before, steps) = (s.active().unwrap().doc.clone(), undo_steps(&s));
    for call in [
        "d.graphicStyles.getByName('Style').applyTo(d.pathItems[0]);",
        "d.graphicStyles.getByName('Style').mergeTo(d.pathItems[0]);",
        "d.brushes[0].applyTo(d.pathItems[0]);",
        "d.symbolItems[0].symbol = d.symbols.getByName('two');",
    ] {
        let e = failure(&mut s, &format!("var d = app.activeDocument; {call}"));
        assert!(e.contains("it is on a locked artboard"), "{call}: {e}");
        assert_eq!(s.active().unwrap().doc, before, "{call}");
        assert_eq!(undo_steps(&s), steps, "{call}");
    }
}

#[test]
fn brushes_apply_to_paths_only_and_once() {
    let (mut s, a) = doc();
    s.execute("text.create", &json!({"x": 10, "y": 250, "text": "hi"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let first = s.execute("brush.list", &json!({})).unwrap()["brushes"][0]["name"].as_str().unwrap().to_string();
    let out =
        log(&mut s, "var b = app.activeDocument.brushes; vc.log(b.typename); vc.log(b[0].typename); vc.log(b[0].name); vc.log(!('removeAll' in b));");
    assert_eq!(out, vec![json!("Brushes"), json!("Brush"), json!(first), json!(true)]);
    let before = resources(&s);
    let e = failure(&mut s, "var d = app.activeDocument; d.brushes[0].applyTo(d.pageItems[0]);");
    assert!(e.contains("PathItem only"), "{e}");
    assert_eq!(resources(&s), before);
    log(&mut s, "var d = app.activeDocument; d.brushes[0].applyTo(d.pathItems[0]);");
    let st = s.active().unwrap().doc.node(a).unwrap().appearance.stroke().cloned().unwrap();
    assert_eq!(st.brush.as_deref(), Some(first.as_str()));
    let steps = undo_steps(&s);
    log(&mut s, "var d = app.activeDocument; d.brushes[0].applyTo(d.pathItems[0]);");
    assert_eq!(undo_steps(&s), steps, "applying the brush a path already draws runs no command");
}

#[test]
fn brushes_refuse_guides_clipping_paths_and_compound_members() {
    let (mut s, a) = doc();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    let (m1, m2) = (rect(&mut s, 100.0, 20.0, 30.0, 40.0), rect(&mut s, 150.0, 20.0, 30.0, 40.0));
    s.execute("select.set", &json!({"ids": [m1.0, m2.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let (c1, c2) = (rect(&mut s, 200.0, 20.0, 30.0, 40.0), rect(&mut s, 210.0, 30.0, 10.0, 10.0));
    s.execute("select.set", &json!({"ids": [c1.0, c2.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let pick = |test: &str| {
        format!(
            "var d = app.activeDocument, p = null; for (var i = 0; i < d.pathItems.length; i++) {{ var q = d.pathItems[i]; if ({test}) p = q; }}\
             d.brushes[0].applyTo(p);"
        )
    };
    for test in ["q.guides", "q.clipping", "q.parent.typename == 'CompoundPathItem'"] {
        let before = resources(&s);
        let steps = undo_steps(&s);
        let e = failure(&mut s, &pick(test));
        assert!(e.contains("does not apply to a guide"), "{test}: {e}");
        assert_eq!((resources(&s), undo_steps(&s)), (before, steps), "{test}");
    }
}

#[test]
fn several_resource_edits_are_one_undo_step_and_a_failure_puts_them_back() {
    let (mut s, _) = doc();
    let steps = undo_steps(&s);
    log(&mut s, "var d = app.activeDocument; d.swatches.add().name = 'One'; d.spots.add().name = 'Two'; d.swatchGroups.add().name = 'Three';");
    assert_eq!(undo_steps(&s), steps + 1);
    let before = resources(&s);
    let e = failure(&mut s, "var d = app.activeDocument; d.swatches.add().name = 'Four'; d.swatches.removeAll(); throw new Error('stop');");
    assert!(e.contains("stop"), "{e}");
    assert_eq!(resources(&s), before);
}

#[test]
fn a_swatch_that_undo_removed_stays_stale_when_a_new_swatch_takes_its_name() {
    for make in ["vc.run('swatch.new', {name: n, color: '#ff0000'}); vc.log(true);", "vc.log(d.swatches.add().name == n);"] {
        let (mut s, _) = doc();
        let out = log(
            &mut s,
            &format!(
                "var d = app.activeDocument, k = d.swatches.length, w = d.swatches.add(), n = w.name; app.undo();\
                 vc.log(d.swatches.length == k); {make}\
                 try {{ vc.log(w.name); }} catch (e) {{ vc.log(e.message); }}"
            ),
        );
        assert_eq!(out[..2], [json!(true), json!(true)], "{make}: undo removes the swatch, and the new one takes its name");
        assert!(out[2].as_str().is_some_and(|m| m.contains("Stale Swatch")), "{make}: {out:?}");
    }
}

#[test]
fn swatch_objects_made_before_a_revert_are_stale() {
    let (mut s, _) = doc();
    let path = std::env::temp_dir().join(format!("vc-resources-revert-{}.vectorcraft", std::process::id()));
    s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, w = d.swatches.getByName('Black');\
         vc.run('shape.rectangle', {x: 1, y: 1, width: 5, height: 5}); vc.run('file.revert', {});\
         try { vc.log(w.name); } catch (e) { vc.log(e.message); }\
         var again = app.activeDocument.swatches.getByName('Black'); vc.log(again.name); vc.log(again === w);",
    );
    let _ = std::fs::remove_file(&path);
    assert!(out[0].as_str().is_some_and(|m| m.contains("Stale Swatch")), "{out:?}");
    assert_eq!(out[1..], [json!("Black"), json!(false)], "a swatch object made after the revert names the reverted swatch");
}

#[test]
fn brushes_refuse_paths_in_a_compound_shape_at_any_depth() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "rgb"})).unwrap();
    let (m1, m2, m3) = (rect(&mut s, 10.0, 20.0, 30.0, 40.0), rect(&mut s, 30.0, 30.0, 30.0, 40.0), rect(&mut s, 50.0, 40.0, 30.0, 40.0));
    s.execute("select.set", &json!({"ids": [m1.0, m2.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g, m3.0]})).unwrap();
    s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let before = resources(&s);
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var d = app.activeDocument, n = d.pathItems.length, e = [];\
         for (var i = 0; i < n; i++) { try { d.brushes[0].applyTo(d.pathItems[i]); e.push('applied'); }\
         catch (x) { e.push(x.message.indexOf('compound shape') >= 0); } }\
         vc.log(n); vc.log(e);",
    );
    assert_eq!(out, vec![json!(3), json!([true, true, true])], "the grouped members and the direct member are refused");
    assert_eq!((resources(&s), undo_steps(&s)), (before, steps));
}

#[test]
fn a_swatch_color_converts_through_the_profiles_of_its_own_document() {
    use vectorcraft_color::{Color, cms};
    if !super::in_own_process("tests::script_dom_resources::a_swatch_color_converts_through_the_profiles_of_its_own_document") {
        return;
    }
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA51_CMYK})).unwrap();
    let rgb = Color::rgb(51.0 / 255.0, 128.0 / 255.0, 204.0 / 255.0);
    let own = {
        let c = crate::cmd::colormgmt::doc_cms(&s.active().unwrap().doc);
        c.convert(&rgb, cms::Model::Cmyk, c.settings().intent)
    };
    let working = {
        let c = cms::working();
        c.convert(&rgb, cms::Model::Cmyk, c.settings().intent)
    };
    assert_ne!(own, working, "the assigned profile converts the color differently");
    s.execute("swatch.new", &json!({"name": "Sky", "color": serde_json::to_value(working).unwrap()})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    log(
        &mut s,
        "var w = null; for (var i = 0; i < app.documents.length; i++) { try { w = app.documents[i].swatches.getByName('Sky'); } catch (e) {} }\
         var c = new RGBColor(); c.red = 51; c.green = 128; c.blue = 204; w.color = c;",
    );
    let sky = s.documents().iter().find_map(|st| st.doc.swatch("Sky").map(|w| w.paint.clone()));
    let Some(vectorcraft_color::Paint::Solid { color, .. }) = sky else { panic!("Sky is a solid color: {sky:?}") };
    assert_ne!(color, working, "the swatch takes the color its own document's profile gives");
    assert_eq!(color, own);
}
