//! Load Actions… on the steps of an `.aia` action set that were recorded with values
//! ([`super::recorded`]). Every set here is written for the test, from the layout the engine's
//! `actionSet.read` module describes.

use craft::automation::actions::ActionStep;

use super::tests_support::*;
use super::*;

const POINTS: i64 = 592_476_268;
const PERCENT: i64 = 592_474_723;

fn hex(text: &str) -> String {
    format!("[ {} {} ]", text.len(), text.bytes().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The inside of a `/parameter-N` block: the value with the key `name` spells, of type `kind`.
fn value(name: &str, kind: &str, value: &str) -> String {
    let key = name.bytes().fold(0i64, |key, b| key * 256 + i64::from(b));
    format!("/key {key} /showInPalette 4294967295 /type ({kind}) /value {value}")
}

fn flag(name: &str, on: u8) -> String {
    value(name, "boolean", &on.to_string())
}

fn whole(name: &str, n: i64) -> String {
    value(name, "integer", &n.to_string())
}

fn choice(name: &str, n: i64) -> String {
    format!("{} /name {}", value(name, "enumerated", &n.to_string()), hex("Shown"))
}

fn real(name: &str, n: &str) -> String {
    value(name, "real", n)
}

fn measure(name: &str, n: &str, unit: i64) -> String {
    format!("{} /unit {unit}", value(name, "unit real", n))
}

fn text(name: &str, t: &str) -> String {
    value(name, "ustring", &hex(t))
}

/// A step to load: its internal name, its label (none when empty) and its recorded values.
type Step<'a> = (&'a str, &'a str, Vec<String>);

/// A set named `Values` whose one action, `A`, has `steps`.
fn set_of(steps: &[Step]) -> String {
    let events: String = steps
        .iter()
        .enumerate()
        .map(|(i, (name, label, values))| {
            let label = if label.is_empty() { String::new() } else { format!("/localizedName {} ", hex(label)) };
            let params: String = values.iter().enumerate().map(|(n, v)| format!("/parameter-{} {{ {v} }} ", n + 1)).collect();
            format!(
                "/event-{} {{ /useRulersIn1stQuadrant 0 /internalName ({name}) {label}/isOn 1 /parameterCount {} {params}}} ",
                i + 1,
                values.len()
            )
        })
        .collect();
    format!("/version 3 /name {} /action-1 {{ /name {} {events}}}", hex("Values"), hex("A"))
}

/// The steps that come in of `steps`, and the names of the ones left out, after checking that every
/// step is one or the other and that the count is right.
fn load(steps: &[Step]) -> (Vec<ActionStep>, Vec<String>) {
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set_of(steps) })).unwrap();
    let loaded = set_actions(&app, 3)[0].steps.clone();
    let left_out: Vec<String> = r["skipped"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap().to_string()).collect();
    assert_eq!(r["leftOut"], left_out.len());
    assert_eq!(loaded.len() + left_out.len(), steps.len());
    (loaded, left_out)
}

/// Each of `values` replaced or removed in turn, one more value and one twice: every list differs from
/// `values` by one fault.
fn damaged(values: &[String]) -> Vec<Vec<String>> {
    let mut out = vec![];
    for i in 0..values.len() {
        let mut missing = values.to_vec();
        missing.remove(i);
        out.push(missing);
        let mut other_type = values.to_vec();
        other_type[i] = values[i].replacen("/type (", "/type (x", 1);
        out.push(other_type);
        let mut other_key = values.to_vec();
        other_key[i] = values[i].replacen("/key ", "/key 1", 1);
        out.push(other_key);
    }
    let mut extra = values.to_vec();
    extra.push(whole("xtra", 0));
    out.push(extra);
    let mut twice = values.to_vec();
    twice.push(values[0].clone());
    out.push(twice);
    out
}

fn move_values(right: &str, up: &str, copy: u8) -> Vec<String> {
    vec![measure("hozn", right, POINTS), measure("vtcl", up, POINTS), flag("copy", copy)]
}

fn scale_values(uniform: u8, x: &str, y: &str) -> Vec<String> {
    vec![flag("unfm", uniform), flag("line", 1), measure("hozn", x, PERCENT), measure("vtcl", y, PERCENT), flag("copy", 0)]
}

fn blend_values(menu: i64, steps: i64, rota: i64) -> Vec<String> {
    vec![choice("menu", menu), whole("step", steps), choice("rota", rota)]
}

fn expand_values(object: u8, fill: u8, stroke: u8, gradient: u8) -> Vec<String> {
    vec![flag("objt", object), flag("fill", fill), flag("strk", stroke), flag("smth", gradient)]
}

fn menu_values(item: &str, label: &str) -> Vec<String> {
    vec![text("itnm", item), text("lcnm", label), whole("cmid", 1234)]
}

/// Load Actions… brings in each step recorded with values that has a reader, found by its internal
/// name whatever its label, as the command and params that its values stand for. The set saves to
/// VectorCraft's own file and loads back the same.
#[test]
fn recorded_steps_come_in_with_their_values() {
    let full_stroke = vec![
        measure("wdth", "2.5", POINTS),
        choice("cap.", 2),
        choice("join", 1),
        real("mter", "4.0"),
        choice("algn", 2),
        whole("dlen", 0),
        flag("dadj", 1),
        text("ahd1", "[None]"),
        text("ahd2", "[なし]"),
        real("asc1", "100.0"),
        real("asc2", "100.0"),
        choice("ahal", 0),
    ];
    let full_stroke_params = json!({
        "weight": 2.5, "cap": "square", "join": "round", "miterLimit": 4.0, "align": "outside", "dash": null,
        "startArrow": null, "endArrow": null, "arrowAlign": "tip",
    });
    let cases: Vec<(&str, Vec<String>, &str, Value)> = vec![
        ("adobe_move", move_values("12.5", "-3", 1), "object.move", json!({"dx": 12.5, "dy": 3.0, "copy": true})),
        (
            "adobe_scale",
            scale_values(0, "50.0", "-150"),
            "object.scale",
            json!({
                "sx": 50.0, "sy": -150.0, "basis": "page", "pivot": "page", "strokes": true, "copy": false,
                "guideBox": true, "guideLines": true,
            }),
        ),
        ("ai_plugin_pathfinder", vec![choice("name", 0)], "object.pathfinder.unite", json!({})),
        ("ai_plugin_pathfinder", vec![choice("name", 3)], "object.pathfinder.minusFront", json!({})),
        ("ai_plugin_pathfinder", vec![choice("name", 9)], "object.pathfinder.crop", json!({})),
        ("ai_plugin_alignPalette", vec![choice("type", 1)], "object.align", json!({"horizontal": "left", "to": "auto"})),
        ("ai_plugin_alignPalette", vec![choice("type", 6)], "object.align", json!({"vertical": "bottom", "to": "auto"})),
        ("ai_plugin_expand", expand_values(1, 0, 1, 0), "object.expand", json!({"object": true, "fill": false, "stroke": true})),
        ("ai_plugin_changeCase", vec![choice("type", 3)], "type.changeCase", json!({"case": "sentence"})),
        ("ai_plugin_planetx", vec![choice("menu", 1)], "livePaint.make", json!({})),
        ("ai_plugin_planetx", vec![choice("menu", 4)], "livePaint.expand", json!({})),
        ("ai_plugin_Layer", vec![whole("muid", 18), text("name", "Shown")], "layer.clippingMask.toggle", json!({})),
        ("ai_plugin_liveblend", blend_values(5, 1000, 1), "object.blend.options", json!({"spacing": "steps", "steps": 1000, "orientation": "path"})),
        ("ai_plugin_transparency", vec![flag("clip", 0)], "transparency.setOpacityMask", json!({"clip": false})),
        ("ai_plugin_appearance", vec![choice("menu", 6)], "appearance.clear", json!({})),
        ("ai_release_compound_shape", vec![whole("rlse", 0)], "object.compoundShape.release", json!({})),
        ("ai_plugin_setStroke", vec![measure("wdth", "0", POINTS)], "stroke.set", json!({"weight": 0.0})),
        ("ai_plugin_setStroke", full_stroke, "stroke.set", full_stroke_params),
    ];
    let steps: Vec<Step> = cases.iter().enumerate().map(|(i, (name, values, ..))| (*name, ["", "Group"][i % 2], values.clone())).collect();
    let mut app = app_with_sets();
    let r = app.run(LOAD_SET, json!({ "data": set_of(&steps) })).unwrap();
    assert_eq!((r["leftOut"].clone(), r["skipped"].clone()), (json!(0), json!([])));
    let expected: Vec<ActionStep> = cases.iter().map(|(.., command, params)| ActionStep::new(*command, params.clone())).collect();
    assert_eq!(set_actions(&app, 3)[0].steps, expected);

    let saved = set_file(&app, 3);
    app.run(LOAD_SET, json!({ "data": saved })).unwrap();
    assert_eq!(set_actions(&app, 4)[0].steps, expected, "the saved set");
}

/// A step whose values are not exactly the ones its reader knows is left out, listed by its label and
/// counted: with a value missing, repeated, of another type or key, or added.
#[test]
fn a_recorded_step_with_other_values_is_left_out() {
    let good: Vec<(&str, Vec<String>)> = vec![
        ("adobe_move", move_values("1", "1", 0)),
        ("adobe_scale", scale_values(0, "50", "50")),
        ("ai_plugin_pathfinder", vec![choice("name", 0)]),
        ("ai_plugin_alignPalette", vec![choice("type", 1)]),
        ("ai_plugin_expand", expand_values(1, 1, 1, 0)),
        ("ai_plugin_changeCase", vec![choice("type", 0)]),
        ("ai_plugin_planetx", vec![choice("menu", 1)]),
        ("ai_plugin_Layer", vec![whole("muid", 18), text("name", "Shown")]),
        ("ai_plugin_liveblend", blend_values(5, 3, 0)),
        ("ai_plugin_transparency", vec![flag("clip", 1)]),
        ("ai_plugin_appearance", vec![choice("menu", 6)]),
        ("ai_release_compound_shape", vec![whole("rlse", 0)]),
        ("ai_plugin_setStroke", vec![choice("cap.", 0)]),
        ("adobe_commandManager", menu_values("group", "Group")),
    ];
    for (name, values) in good {
        assert_eq!(load(&[(name, "Shown", values.clone())]).0.len(), 1, "{name}");
        let steps: Vec<Step> = damaged(&values).into_iter().map(|v| (name, "Sample Step", v)).collect();
        let (loaded, left_out) = load(&steps);
        assert_eq!((loaded, left_out.len()), (vec![], steps.len()), "{name}");
    }
}

/// A value out of its range, in another unit, or that no published source explains leaves its step
/// out, and so does a step with an unknown internal name, a Move step recorded with rulers in the first
/// quadrant or a step, with or without values, that opens its dialog during playback (but not Change
/// Case, which has none). The values at the edge of each range come in.
#[test]
fn recorded_values_are_bounded() {
    let stroke = |values: Vec<String>| ("ai_plugin_setStroke", "Out", values);
    // The arrowheads' scales on a stroke whose ends both have no arrowhead.
    let arrow_scales = |start: &str, end: &str| {
        vec![measure("wdth", "1", POINTS), text("ahd1", "[None]"), text("ahd2", "[None]"), real("asc1", start), real("asc2", end)]
    };
    let out: Vec<Step> = vec![
        ("adobe_move", "Out", move_values("4000000.5", "0", 0)),
        ("adobe_move", "Out", move_values("0", "-4000001", 0)),
        ("adobe_move", "Out", move_values("1e999", "0", 0)),
        ("adobe_move", "Out", move_values("0", "0", 2)),
        ("adobe_move", "Out", vec![measure("hozn", "1", PERCENT), measure("vtcl", "1", POINTS), flag("copy", 0)]),
        ("adobe_move", "Out", vec![value("hozn", "unit real", "1"), measure("vtcl", "1", POINTS), flag("copy", 0)]),
        ("adobe_scale", "Out", scale_values(1, "50", "50")),
        ("adobe_scale", "Out", scale_values(0, "0", "50")),
        ("adobe_scale", "Out", scale_values(0, "50", "0")),
        // Not 0, but a hundredth of it is.
        ("adobe_scale", "Out", scale_values(0, "5e-324", "50")),
        ("adobe_scale", "Out", scale_values(0, "50", "-5e-324")),
        ("adobe_scale", "Out", scale_values(0, "50", "100000.5")),
        ("ai_plugin_pathfinder", "Out", vec![choice("name", 10)]),
        ("ai_plugin_pathfinder", "Out", vec![choice("name", -1)]),
        ("ai_plugin_alignPalette", "Out", vec![choice("type", 0)]),
        ("ai_plugin_alignPalette", "Out", vec![choice("type", 7)]),
        ("ai_plugin_expand", "Out", expand_values(0, 0, 0, 0)),
        ("ai_plugin_expand", "Out", expand_values(1, 1, 1, 1)),
        ("ai_plugin_changeCase", "Out", vec![choice("type", 4)]),
        ("ai_plugin_planetx", "Out", vec![choice("menu", 3)]),
        ("ai_plugin_Layer", "Out", vec![whole("muid", 17), text("name", "Shown")]),
        ("ai_plugin_liveblend", "Out", blend_values(5, 0, 0)),
        ("ai_plugin_liveblend", "Out", blend_values(5, 1001, 0)),
        ("ai_plugin_liveblend", "Out", blend_values(4, 3, 0)),
        ("ai_plugin_liveblend", "Out", blend_values(5, 3, 2)),
        ("ai_plugin_appearance", "Out", vec![choice("menu", 5)]),
        ("ai_release_compound_shape", "Out", vec![whole("rlse", 1)]),
        ("sample_step", "Out", vec![choice("name", 0)]),
        stroke(vec![measure("wdth", "1000.5", POINTS)]),
        stroke(vec![measure("wdth", "-1", POINTS)]),
        stroke(vec![choice("cap.", 3)]),
        stroke(vec![choice("join", 3)]),
        stroke(vec![real("mter", "0.5")]),
        stroke(vec![real("mter", "500.5")]),
        stroke(vec![choice("algn", 3)]),
        stroke(vec![whole("dlen", 2)]),
        stroke(vec![choice("cap.", 0), flag("dadj", 0)]),
        stroke(vec![measure("wdth", "1", POINTS), text("ahd1", "Arrow 1")]),
        stroke(vec![text("ahd1", "[None]"), text("ahd2", "[None]")]),
        stroke(vec![measure("wdth", "1", POINTS), text("ahd1", "[None]"), real("asc1", "100")]),
        stroke(arrow_scales("0.5", "100")),
        stroke(arrow_scales("1000.5", "100")),
        stroke(arrow_scales("100", "0.5")),
        stroke(arrow_scales("100", "1000.5")),
        stroke(vec![choice("ahal", 2)]),
    ];
    let (loaded, left_out) = load(&out);
    assert_eq!(loaded, []);
    assert_eq!(left_out, vec!["Out"; out.len()]);

    let edges: Vec<Step> = vec![
        ("adobe_move", "In", move_values("4000000", "-4000000", 0)),
        ("adobe_scale", "In", scale_values(0, "100000", "-100000")),
        ("ai_plugin_liveblend", "In", blend_values(5, 1, 0)),
        ("ai_plugin_setStroke", "In", vec![measure("wdth", "1000", POINTS), real("mter", "500")]),
        ("ai_plugin_setStroke", "In", vec![real("mter", "1")]),
        ("ai_plugin_setStroke", "In", arrow_scales("1", "1000")),
        ("ai_plugin_setStroke", "In", arrow_scales("1000", "1")),
    ];
    assert_eq!(load(&edges).0.len(), edges.len());

    let moved: Step = ("adobe_move", "Move", move_values("1", "1", 0));
    let upper: Step = ("ai_plugin_changeCase", "Change Case", vec![choice("type", 0)]);
    let group: Step = ("sample_group", "Group", vec![]);
    for (step, flags, left_out) in [
        (&group, "/useRulersIn1stQuadrant 0 /showDialog 0", 0),
        (&group, "/useRulersIn1stQuadrant 0 /hasDialog 1 /showDialog 1", 1),
        (&moved, "/useRulersIn1stQuadrant 0 /showDialog 0", 0),
        (&moved, "/useRulersIn1stQuadrant 1", 1),
        (&moved, "/useRulersIn1stQuadrant 0 /showDialog 1", 1),
        (&upper, "/useRulersIn1stQuadrant 0 /hasDialog 1 /showDialog 1", 0),
    ] {
        let set = set_of(std::slice::from_ref(step)).replacen("/useRulersIn1stQuadrant 0", flags, 1);
        assert_eq!(app_with_sets().run(LOAD_SET, json!({ "data": set })).unwrap()["leftOut"], left_out, "{} {flags}", step.0);
    }
}

/// A step whose values run past the 100,000 that are kept of a set is left out whole: it does not come
/// in with the values that were kept. The same step with its last value the 100,000th comes in.
#[test]
fn a_recorded_step_cut_by_the_value_cap_is_left_out() {
    let stroke: Step = ("ai_plugin_setStroke", "Set Stroke", vec![measure("wdth", "2", POINTS), choice("cap.", 2)]);
    let filler = |n: usize| -> Step<'static> { ("sample_step", "Filler", vec!["/key 1 /value 0".to_string(); n]) };

    let (loaded, left_out) = load(&[filler(99_998), stroke.clone()]);
    assert_eq!(loaded, [ActionStep::new("stroke.set", json!({"weight": 2.0, "cap": "square"}))]);
    assert_eq!(left_out, ["Filler"]);

    let (loaded, left_out) = load(&[filler(99_999), stroke]);
    assert_eq!(loaded, []);
    assert_eq!(left_out, ["Filler", "Set Stroke"]);
}

/// A recorded menu item comes in as the command that its menu command string names, whatever its
/// label's language, else as the command that its label stands for. One for a file command, a
/// clipboard paste, an artboard command that needs its artboard or a menu item VectorCraft doesn't
/// know is left out and listed by the item's label, or by the step's label when that is blank or
/// longer than 1,024 bytes. One whose menu command string is longer than that is left out too.
#[test]
fn recorded_menu_items_come_in_as_menu_commands() {
    let item = |item: &str, label: &str| ("adobe_commandManager", "Select Menu Item", menu_values(item, label));
    let commands = [
        ("selectall", "select.all"),
        ("deselectall", "select.none"),
        ("group", "object.group"),
        ("ungroup", "object.ungroup"),
        ("makeMask", "object.clippingMask.make"),
        ("releaseMask", "object.clippingMask.release"),
        ("compoundPath", "object.compoundPath.make"),
        ("noCompoundPath", "object.compoundPath.release"),
    ];
    let mut steps: Vec<Step> = commands.iter().map(|(name, _)| item(name, "Gruppieren")).collect();
    steps.push(item("sample item", "UNGROUP"));
    let long = "Group ".repeat(171) + "Long";
    steps.extend([
        item("sample item", "Close"),
        item("sample item", "Paste"),
        item("Fit Artboard to artwork bounds", "Fit to Artwork Bounds"),
        item("sample item", "Sample Thing"),
        item("sample item", " "),
        item("sample item", &long),
        item(&long, "Ungroup"),
    ]);
    let (loaded, left_out) = load(&steps);
    let mut expected: Vec<&str> = commands.iter().map(|(_, id)| *id).collect();
    expected.push("object.ungroup");
    assert_eq!(loaded, expected.into_iter().map(|id| ActionStep::new(id, json!({}))).collect::<Vec<_>>());
    assert!(long.len() > 1024);
    assert_eq!(left_out, ["Close", "Paste", "Fit to Artwork Bounds", "Sample Thing", "Select Menu Item", "Select Menu Item", "Ungroup"]);
}

/// Playing a loaded action moves the selected object by the recorded distances, right and up, and
/// gives it the recorded stroke weight. A loaded Align step takes one selected object to the edge of
/// its artboard.
#[test]
fn a_loaded_action_plays_its_recorded_values() {
    let mut app = app_with_sets();
    let steps: [Step; 3] = [
        ("adobe_commandManager", "", menu_values("selectall", "All")),
        ("adobe_move", "", move_values("5", "3", 0)),
        ("ai_plugin_setStroke", "", vec![measure("wdth", "7", POINTS)]),
    ];
    app.run(LOAD_SET, json!({ "data": set_of(&steps) })).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let before = bounds(&app);
    play(&mut app, 3, 0).unwrap();
    let after = bounds(&app);
    assert_eq!((after.x0 - before.x0, after.y0 - before.y0), (5.0, -3.0));
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    assert_eq!(node.appearance.stroke().unwrap().width, 7.0);

    let align: Step = ("ai_plugin_alignPalette", "", vec![choice("type", 1)]);
    app.run(LOAD_SET, json!({ "data": set_of(&[align]) })).unwrap();
    play(&mut app, 4, 0).unwrap();
    let board = app.session.active().unwrap().doc.artboards[0].rect;
    assert_eq!((bounds(&app).x0, bounds(&app).y0), (board.x0, after.y0));
}
