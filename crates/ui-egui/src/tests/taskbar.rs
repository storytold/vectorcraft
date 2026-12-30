//! The Contextual Task Bar's offer for each kind of selection and tool, and what its controls do.
//! The offer rule is asserted on `task_bar::offered`, in three tables (selection kinds, type, tools);
//! the controls are driven by name through the framework's `Fixture`: open paths offer Join and Edit
//! Path, compound paths and clipping masks their Release, type converts between point and area type,
//! a basic shape shows its properties in place of Lock, the Smooth tool its Fidelity, and Type and
//! the Type tools the font controls.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::{Fixture, Target};
use craft_geom::Point;
use egui::{Key, Modifiers, Pos2, Rect, Ui, Vec2, vec2};
use serde_json::json;
use vectorcraft_doc::text::TextKind;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use crate::canvas::task_bar::{Offer, chip_paints, images_with_other_art, offered};
use crate::dialogs::simplify_slider::StripKind;
use crate::{VectorcraftApp, canvas};

mod replay;

include!("../tests/support/tests/taskbar.rs");

/// The bar's offer once the canvas is laid out.
pub(crate) fn offer(app: &mut VectorcraftApp) -> Option<Offer> {
    on_canvas(app, |rig| {
        rig.fx.settle();
        offered(&mut rig.app())
    })
}

/// Whether the bar shows the action labelled `what` or the chip with id `what`.
fn shows(o: &Offer, what: &str) -> bool {
    o.actions.iter().any(|a| a.0 == what) || o.chips.iter().any(|c| c.id(o.shape.is_some()) == what)
}

/// Whether the bar offers `what` by label, by Bar Actions id or as a chip, hidden or not.
fn offers(o: &Offer, what: &str) -> bool {
    shows(o, what) || o.listed.iter().any(|l| l.0 == what || l.1 == Some(what))
}

fn names_of(o: &Offer) -> Vec<&str> {
    o.actions.iter().map(|a| a.0).chain(o.chips.iter().map(|c| c.id(o.shape.is_some()))).chain(o.listed.iter().filter_map(|l| l.1)).collect()
}

/// A table row: a setup, and what the bar then offers (`None`: no bar).
type Setup = Box<dyn Fn(&mut VectorcraftApp)>;

struct Row {
    case: String,
    setup: Setup,
    expect: Option<Expect>,
}

struct Expect {
    has: &'static [&'static str],
    lacks: &'static [&'static str],
    fonts: Option<bool>,
}

fn row(case: impl Into<String>, setup: impl Fn(&mut VectorcraftApp) + 'static, has: &'static [&'static str], lacks: &'static [&'static str]) -> Row {
    Row { case: case.into(), setup: Box::new(setup), expect: Some(Expect { has, lacks, fonts: None }) }
}

fn without(case: impl Into<String>, setup: impl Fn(&mut VectorcraftApp) + 'static) -> Row {
    Row { case: case.into(), setup: Box::new(setup), expect: None }
}

impl Row {
    /// The row also says whether the bar shows the font controls.
    fn fonts(mut self, fonts: bool) -> Self {
        if let Some(expect) = &mut self.expect {
            expect.fonts = Some(fonts);
        }
        self
    }
}

/// Runs every row on a new document under the Selection tool: the offer is what the row says, and the
/// bar's node is there exactly when the offer is.
fn check(rows: Vec<Row>) {
    for Row { case, setup, expect } in rows {
        let mut app = app();
        app.run("tool.select", json!({"tool": "selection"})).unwrap();
        setup(&mut app);
        let (offer, drawn) = on_canvas(&mut app, |rig| {
            let drawn = rig.target(BAR).is_some();
            (offered(&mut rig.app()), drawn)
        });
        assert_eq!(drawn, offer.is_some(), "{case}: the bar's node follows the offer");
        match (expect, offer) {
            (None, None) => {}
            (None, Some(o)) => panic!("{case}: no bar expected, offered {:?}", names_of(&o)),
            (Some(_), None) => panic!("{case}: a bar expected"),
            (Some(e), Some(o)) => {
                for what in e.has {
                    assert!(offers(&o, what), "{case}: {what} in {:?}", names_of(&o));
                }
                for what in e.lacks {
                    assert!(!offers(&o, what), "{case}: {what} is left out of {:?}", names_of(&o));
                }
                if let Some(fonts) = e.fonts {
                    assert_eq!(o.fonts, fonts, "{case}: the font controls");
                }
            }
        }
    }
}

fn open_line(app: &mut VectorcraftApp) -> u64 {
    id(app.run("path.create", json!({"anchors": [{"x": 50, "y": 200}, {"x": 150, "y": 80}, {"x": 250, "y": 200}]})).unwrap())
}

/// Type on a path, along an open line or around a closed circle.
fn path_type(app: &mut VectorcraftApp, closed: bool) -> u64 {
    let (d, at) =
        if closed { ("M100 300 A100 100 0 1 1 300 300 A100 100 0 1 1 100 300 Z", json!([90, 300])) } else { ("M60 150 L340 150", json!([60, 150])) };
    let path = id(app.run("path.create", json!({ "d": d })).unwrap());
    id(app.run("text.createInPath", json!({"path": path, "mode": "onPath", "text": "Along", "at": at})).unwrap())
}

/// Puts type `t` in a thread with a new frame, then selects it alone.
fn thread(app: &mut VectorcraftApp, t: u64) {
    let frame = id(app.run("shape.rectangle", json!({"x": 60, "y": 300, "width": 200, "height": 100})).unwrap());
    select(app, &[t, frame]);
    app.run("text.thread.create", json!({})).unwrap();
    select(app, &[t]);
}

/// Whether the bar offers Make Clipping Mask, worked out by counting the selected images: some of
/// the selected ids, but not all, are images.
fn mixed_by_count(st: &vectorcraft_engine::DocState) -> bool {
    let n = st.selection.len();
    let images = st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).filter(|o| matches!(o.kind, NodeKind::Image(_))).count();
    images > 0 && images < n
}

/// Sets the selected objects and anchors directly, as no command can select an id with no object,
/// and moves the document's revision as every selection change does.
fn set_selection(app: &mut VectorcraftApp, ids: &[u64], anchors: &[u64]) {
    let st = app.session.active_mut().unwrap();
    st.selection.objects = ids.iter().map(|i| NodeId(*i)).collect();
    st.selection.anchors = anchors.iter().map(|i| (NodeId(*i), [(0, 0)].into_iter().collect())).collect();
    st.revision += 1;
}

/// The path's anchors (its first subpath).
fn anchors(app: &VectorcraftApp, id: u64) -> Vec<craft_geom::Anchor> {
    match kind(app, id) {
        NodeKind::Path { path, .. } => path.subpaths[0].anchors.to_vec(),
        k => panic!("not a path: {k:?}"),
    }
}

/// The basic shape tools: the tool ids, and the Shape Properties heading each tool's shape shows.
const SHAPE_TOOLS: [(&str, &str); 5] = [
    ("rectangle", "Rectangle Properties:"),
    ("roundedRectangle", "Rectangle Properties:"),
    ("ellipse", "Ellipse Properties:"),
    ("polygon", "Polygon Properties:"),
    ("star", "Star Properties:"),
];

/// The Type tools whose bar shows the font and Fill controls.
const TYPE_TOOLS: [&str; 6] = ["type", "areaType", "typeOnPath", "verticalType", "verticalAreaType", "verticalTypeOnPath"];

/// Draw with `tool` by dragging across the canvas from the document point `from` to `to`, and return
/// whether the task bar showed partway through the drag.
fn drag_with(app: &mut VectorcraftApp, tool: &str, from: (f64, f64), to: (f64, f64)) -> bool {
    app.run("tool.select", json!({ "tool": tool })).unwrap();
    on_canvas(app, |rig| {
        rig.fx.settle();
        let view = rig.app().canvas_view().expect("the canvas is laid out");
        let (a, b) = (view.to_screen(Point::new(from.0, from.1)), view.to_screen(Point::new(to.0, to.1)));
        rig.fx.drag_hold_at(a, b - a);
        let shown_mid_drag = rig.fx.by_label(BAR).is_some();
        rig.fx.release_at(b);
        shown_mid_drag
    })
}

/// Opens the bar's Font Size presets with Alt+Down in the size field.
fn open_the_size_list(rig: &mut Rig) {
    let field = rig.painted("20 pt").into_iter().next().expect("the bar shows the size field").center();
    rig.fx.click_at(field);
    rig.fx.key(Key::ArrowDown, Modifiers::ALT);
    rig.settle();
    assert!(rig.has_text("24"), "the size presets are open");
}

/// A hovered Font Size preset resizes the type, and the bar and the list it opened stay where they were, so the row
/// stays under the pointer: before, the bar followed the type and a different row came under the pointer, which previewed
/// again (#12650).
#[test]
fn the_task_bar_holds_its_place_while_a_font_size_previews_under_the_pointer() {
    let mut app = app();
    let t = type_with_a_size_list(&mut app);
    on_canvas(&mut app, |rig| {
        open_the_size_list(rig);
        let before = offered(&mut rig.app()).expect("the bar hangs under the selected type").anchor;
        let row = rig.painted("24").last().expect("a 24 row").center();
        rig.fx.frame(vec![egui::Event::PointerMoved(row)]);
        rig.settle();
        assert_eq!(sizes(&rig.app(), t), [("Hello".to_string(), 24.0)], "the row under the pointer previews");
        assert_eq!(offered(&mut rig.app()).unwrap().anchor, before, "the bar stays under where the type was");
        let under = rig.painted("24").iter().any(|r| r.contains(row));
        assert!(under, "the same row is still under the pointer");
    });
}

#[test]
fn selection_kinds_offer_their_actions() {
    let basic = |command: &'static str, params: serde_json::Value| {
        move |app: &mut VectorcraftApp| {
            let s = id(app.run(command, params.clone()).unwrap());
            select(app, &[s]);
        }
    };
    let rects = |app: &mut VectorcraftApp| {
        let a = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap());
        let b = id(app.run("shape.ellipse", json!({"x": 60, "y": 20, "width": 30, "height": 30})).unwrap());
        select(app, &[a, b]);
    };
    let shape = || json!({"x": 40, "y": 40, "width": 80, "height": 60});
    let direct_whole = |app: &mut VectorcraftApp| {
        let l = open_line(app);
        app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
        select(app, &[l]);
    };
    let files = std::rc::Rc::new(crate::tests_folder::Folder::new("ui-taskbar-links"));
    let (linked, embedded, placed, unpicked, web) = (files.clone(), files.clone(), files.clone(), files.clone(), files);
    check(vec![
        row(
            "a linked image",
            move |app| {
                can_pick(app);
                place_tile(app, &linked, true);
            },
            &["Image Trace", "Embed", "Relink…", "Edit Original", "embed", "relink", "editOriginal", "Duplicate"],
            &[],
        ),
        row(
            "an embedded image",
            move |app| {
                can_pick(app);
                place_tile(app, &embedded, false);
            },
            &["Image Trace", "Relink…", "relink"],
            &["Embed", "Edit Original"],
        ),
        row(
            "a placed document",
            move |app| {
                can_pick(app);
                place_document(app, &placed);
            },
            &["Embed", "Relink…", "Edit Original", "embed", "relink", "editOriginal", "Duplicate"],
            &["Edit Path", "Offset Path", "Simplify", "Image Trace"],
        ),
        row(
            "an embedded image where no file can be picked",
            move |app| {
                place_tile(app, &unpicked, false);
            },
            &["Image Trace"],
            &["Relink…", "relink"],
        ),
        row(
            "a linked image in the web build",
            move |app| {
                can_pick(app);
                app.services.download = Some(Box::new(|_, _| Ok(())));
                place_tile(app, &web, true);
            },
            &["Embed", "Edit Original"],
            &["Relink…", "relink"],
        ),
        row(
            "an open path",
            |app| {
                let l = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
                select(app, &[l]);
            },
            &["Join", "Edit Path", "Offset Path", "Simplify", "Duplicate"],
            &[],
        ),
        row(
            "a closed path",
            |app| {
                let p = id(app
                    .run("path.create", json!({"anchors": [{"x": 50, "y": 200}, {"x": 150, "y": 80}, {"x": 250, "y": 200}], "closed": true}))
                    .unwrap());
                select(app, &[p]);
            },
            &["Edit Path", "Offset Path"],
            &["Join"],
        ),
        row(
            "a compound path",
            |app| {
                compound(app);
            },
            &["Edit Path", "Release Compound Path"],
            &["Offset Path"],
        ),
        row(
            "a clipping mask",
            |app| {
                clipping_group(app);
            },
            &["Edit Clipping Path", "Release Clipping Mask"],
            &["Ungroup"],
        ),
        row("an image with vector art", image_with_art, &["Make Clipping Mask", "Group"], &["Unite"]),
        row(
            "vector art alone",
            |app| {
                let ids = two_shapes(app);
                select(app, &ids);
            },
            &["Unite", "Group"],
            &["Make Clipping Mask"],
        ),
        row(
            "a compound path under Direct Selection",
            |app| {
                let c = compound(app);
                app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
                select(app, &[c]);
            },
            &["Release Compound Path"],
            &["Edit Path"],
        ),
        row(
            "a path selected whole under Direct Selection",
            direct_whole,
            &["Connect", "convertToCorner", "convertToSmooth", "Simplify", "Smooth", "Duplicate"],
            &["Edit Path", "Offset Path", "Join", "Remove Anchor Points", "Cut Path"],
        ),
        row(
            "anchors picked out",
            |app| {
                let l = open_line(app);
                app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
                app.run("select.anchors", json!({"id": l, "anchors": [[0, 1]]})).unwrap();
            },
            &["Remove Anchor Points", "Connect", "Cut Path", "convertToCorner", "convertToSmooth"],
            &["Edit Path"],
        ),
        row("a rectangle", basic("shape.rectangle", shape()), &["shapeProperties"], &["lock"]),
        row(
            "a rounded rectangle",
            basic("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60, "radius": 10})),
            &["shapeProperties"],
            &["lock"],
        ),
        row("an ellipse", basic("shape.ellipse", shape()), &["shapeProperties"], &["lock"]),
        row("a polygon", basic("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 6})), &["shapeProperties"], &["lock"]),
        row(
            "a closed path keeps Lock",
            |app| {
                let p = id(app
                    .run("path.create", json!({"anchors": [{"x": 50, "y": 200}, {"x": 150, "y": 80}, {"x": 250, "y": 200}], "closed": true}))
                    .unwrap());
                select(app, &[p]);
            },
            &["lock"],
            &["shapeProperties"],
        ),
        row("a star", basic("shape.star", json!({"cx": 200, "cy": 150, "radius1": 40})), &["shapeProperties"], &["lock"]),
        row(
            "a star with live corners",
            |app| {
                let s = id(app.run("shape.star", json!({"cx": 300, "cy": 150, "radius1": 40})).unwrap());
                select(app, &[s]);
                app.run("object.setLiveShape", json!({"radius": 4})).unwrap();
                assert!(matches!(live(app, s), vectorcraft_doc::LiveShape::Star { radii, .. } if !radii.is_empty()));
            },
            &["shapeProperties"],
            &["lock"],
        ),
        row(
            "a group keeps Lock",
            move |app| {
                rects(app);
                app.run("object.group", json!({})).unwrap();
            },
            &["lock"],
            &["shapeProperties"],
        ),
        row("several objects keep Lock", rects, &["lock"], &["shapeProperties"]),
        row(
            "a rectangle under Direct Selection keeps Lock",
            |app| {
                let s = id(app.run("shape.rectangle", json!({"x": 300, "y": 40, "width": 30, "height": 30})).unwrap());
                app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
                select(app, &[s]);
            },
            &["lock"],
            &["shapeProperties"],
        ),
        row(
            "a rectangle under Group Selection keeps Lock",
            |app| {
                let s = id(app.run("shape.rectangle", json!({"x": 300, "y": 40, "width": 30, "height": 30})).unwrap());
                app.run("tool.select", json!({"tool": "groupSelection"})).unwrap();
                select(app, &[s]);
            },
            &["lock"],
            &["shapeProperties"],
        ),
    ]);
}

#[test]
fn type_offers_its_actions_and_font_controls() {
    let text =
        |app: &mut VectorcraftApp, y: u32, content: &str| id(app.run("text.create", json!({"x": 60, "y": y, "text": content, "size": 20})).unwrap());
    let mut rows = vec![
        row(
            "point type",
            |app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap());
                select(app, &[t]);
            },
            &["Create Outlines", "Convert To Area Type", "Dynamic Text", "Duplicate"],
            &["Convert To Point Type"],
        )
        .fonts(true),
        row(
            "area type",
            |app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "area": {"width": 200, "height": 100}, "text": "Fit me"})).unwrap());
                select(app, &[t]);
            },
            &["Convert To Point Type", "Dynamic Text"],
            &["Convert To Area Type"],
        ),
        row(
            "area type in a thread",
            |app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "area": {"width": 200, "height": 100}, "text": "Fit me"})).unwrap());
                thread(app, t);
            },
            &["Convert To Point Type"],
            &["Dynamic Text"],
        ),
        row(
            "type on an open path",
            |app| {
                let t = path_type(app, false);
                select(app, &[t]);
            },
            &["Create Outlines", "Type on a Path Options", "Dynamic Text"],
            &["Convert To Area Type", "Convert To Point Type", "Center on Top", "Center on Bottom"],
        ),
        row(
            "type on a closed path",
            |app| {
                let t = path_type(app, true);
                select(app, &[t]);
            },
            &["Type on a Path Options", "Center on Top", "Center on Bottom", "Dynamic Text"],
            &[],
        ),
        row(
            "type on a path in a thread",
            |app| {
                let t = path_type(app, false);
                thread(app, t);
            },
            &["Create Outlines"],
            &["Dynamic Text"],
        ),
        without("a Type tool before it adds type", |app| {
            app.run("tool.select", json!({"tool": "type"})).unwrap();
        }),
        without("a Type tool with a rectangle", |app| {
            let r = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
            select(app, &[r]);
            app.run("tool.select", json!({"tool": "type"})).unwrap();
        }),
        without("Touch Type with type selected", |app| {
            let t = id(app.run("text.create", json!({"x": 60, "y": 180, "text": "Hello", "size": 20})).unwrap());
            app.run("tool.select", json!({"tool": "touchType"})).unwrap();
            select(app, &[t]);
        }),
    ];
    rows.push(
        row(
            "several type objects",
            move |app| {
                let (a, b) = (
                    id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap()),
                    id(app.run("text.create", json!({"x": 60, "y": 160, "text": "World", "size": 20})).unwrap()),
                );
                select(app, &[a, b]);
            },
            &["Duplicate"],
            &[],
        )
        .fonts(true),
    );
    rows.push(
        row(
            "type with other art",
            |app| {
                let a = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap());
                let r = id(app.run("shape.rectangle", json!({"x": 200, "y": 40, "width": 80, "height": 60})).unwrap());
                select(app, &[a, r]);
            },
            &["Group"],
            &[],
        )
        .fonts(false),
    );
    rows.push(
        row(
            "a rectangle",
            |app| {
                let r = id(app.run("shape.rectangle", json!({"x": 200, "y": 40, "width": 80, "height": 60})).unwrap());
                select(app, &[r]);
            },
            &["Duplicate"],
            &[],
        )
        .fonts(false),
    );
    for tool in TYPE_TOOLS {
        rows.push(
            row(
                format!("the {tool} tool editing type"),
                move |app| {
                    edited_type(app, tool);
                },
                &["fill"],
                &["createOutlines", "convertToAreaType", "dynamicText", "duplicate", "stroke", "recolor", "lock"],
            )
            .fonts(true),
        );
    }
    let _ = text;
    check(rows);
}

#[test]
fn opt_in_task_bar_tracks_selected_text_range_across_lines() {
    let mut app = app();
    let id = app.run("text.create", json!({"x": 60, "y": 80, "text": "first word\nsecond word\nthird", "size": 20})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[id]);
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 5}));
    assert_eq!(app.run("prefs.get", json!({"key": "taskBarFollowsText"})).unwrap(), json!(false), "the opt-in is off by default");
    app.run("prefs.set", json!({"key": "taskBarFollowsText", "value": true})).unwrap();
    let first = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    let selection_before = app.session.active().unwrap().selection.clone();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 6, "caret": 10}));
    let second = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert_ne!(first.center().x, second.center().x, "moving the selected word in the same object moves the bar");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 6, "caret": 22}));
    let multiline = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!(multiline.center().y > second.center().y, "a selection ending on the next line moves the anchor down");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 6, "caret": 23}));
    let after_break = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!(after_break.center().y > multiline.center().y, "a forward selection ending after a line break follows the caret's line");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 22, "caret": 6}));
    let reversed = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!((reversed.center().y - second.center().y).abs() < 1.0, "a reversed multiline range follows its active end");
    assert_eq!(app.session.active().unwrap().selection, selection_before, "following text does not replace object selection");
}

#[test]
fn ending_editing_and_switching_to_artboard_clears_the_text_anchor_cache_without_the_text_route() {
    let mut app = app();
    let id = app.run("text.create", json!({"x": 60, "y": 80, "text": "one two", "size": 20})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[id]);
    app.session.select_tool("type", Default::default()).unwrap();
    app.run("prefs.set", json!({"key": "taskBarFollowsText", "value": true})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
    assert!(offer(&mut app).is_some(), "the bar hangs under the selected text");
    assert!(app.canvas.task_bar_text_anchor.is_some(), "the real anchor route memoizes the text layout");

    app.session.set_tool_option("stopEditing", &json!(true));
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    offer(&mut app);
    assert!(app.canvas.task_bar_text_anchor.is_none(), "the artboard route, which never asks for a text anchor, clears the memoized layout");

    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
    assert!(offer(&mut app).is_some(), "editing again hangs the bar under the selected text");
    assert!(app.canvas.task_bar_text_anchor.is_some(), "active editing memoizes the layout again");
    app.ui.task_bar = false;
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
    });
    assert!(app.canvas.task_bar_text_anchor.is_none(), "dismissing the bar clears the memoized layout without the text route");
}

#[test]
fn opt_in_task_bar_tracks_a_soft_return_at_the_forward_caret() {
    let mut app = app();
    let text = "first\u{2028}second";
    let id = app.run("text.create", json!({"x": 60, "y": 80, "text": text, "size": 20})).unwrap()["id"].as_u64().unwrap();
    select(&mut app, &[id]);
    app.session.select_tool("type", Default::default()).unwrap();
    app.run("prefs.set", json!({"key": "taskBarFollowsText", "value": true})).unwrap();

    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 5}));
    let first_line = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    let after_soft_return = "first\u{2028}".len();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": after_soft_return}));
    let next_line = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!(next_line.center().y > first_line.center().y, "the active caret after U+2028 anchors on the following line");
}

#[test]
fn opt_in_task_bar_uses_line_identity_with_tight_explicit_leading() {
    let mut app = app();
    let id = app.run("text.create", json!({"x": 60, "y": 80, "text": "first\nsecond", "size": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setStyle", json!({"ids": [id], "leading": 2})).unwrap();
    select(&mut app, &[id]);
    app.session.select_tool("type", Default::default()).unwrap();
    app.run("prefs.set", json!({"key": "taskBarFollowsText", "value": true})).unwrap();

    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 5}));
    let first_line = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 11}));
    let second_line = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!(second_line.center().y > first_line.center().y, "laid-out line identity remains distinct with overlapping line quads");
}

#[test]
fn opt_in_task_bar_keeps_a_curved_path_selection_whole_as_the_caret_moves() {
    let mut app = app();
    let id = path_type(&mut app, true);
    app.session.select_tool("typeOnPath", Default::default()).unwrap();
    app.run("prefs.set", json!({"key": "taskBarFollowsText", "value": true})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 5, "caret": 0}));
    let at_start = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 5}));
    let at_end = on_canvas(&mut app, |rig| rig.target(BAR).unwrap().rect);
    assert!((at_start.center().x - at_end.center().x).abs() < 0.5, "the full curved selection stays the task-bar anchor");
    assert!((at_start.center().y - at_end.center().y).abs() < 0.5, "the full curved selection stays the task-bar anchor");
}

/// The objects the shape tools' bar is tried with.
struct Scene {
    rect: u64,
    ellipse: u64,
    group: u64,
    line: u64,
    text: u64,
}

fn scene(app: &mut VectorcraftApp) -> Scene {
    let rect = id(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap());
    let ellipse = id(app.run("shape.ellipse", json!({"x": 60, "y": 20, "width": 30, "height": 30})).unwrap());
    let c = id(app.run("shape.rectangle", json!({"x": 20, "y": 250, "width": 30, "height": 30})).unwrap());
    let d = id(app.run("shape.rectangle", json!({"x": 60, "y": 250, "width": 30, "height": 30})).unwrap());
    select(app, &[c, d]);
    let group = id(app.run("object.group", json!({})).unwrap());
    let line = id(app.run("shape.line", json!({"x1": 150, "y1": 50, "x2": 300, "y2": 120})).unwrap());
    let text = id(app.run("text.create", json!({"x": 150, "y": 200, "text": "Type"})).unwrap());
    Scene { rect, ellipse, group, line, text }
}

#[test]
fn tools_offer_their_bar_or_none() {
    type Pick = fn(&Scene) -> Vec<u64>;
    let picks: [(&str, Pick); 5] = [
        ("nothing", |_| vec![]),
        ("several", |s| vec![s.rect, s.ellipse]),
        ("a group", |s| vec![s.group]),
        ("an open path", |s| vec![s.line]),
        ("type", |s| vec![s.text]),
    ];
    let mut rows = vec![];
    // A basic shape tool's bar is for one closed path selected whole.
    for (tool, _) in SHAPE_TOOLS {
        for (what, pick) in picks {
            rows.push(without(format!("{tool} with {what}"), move |app| {
                let s = scene(app);
                app.run("tool.select", json!({ "tool": tool })).unwrap();
                select(app, &pick(&s));
            }));
        }
        rows.push(without(format!("{tool} with anchors"), move |app| {
            let s = scene(app);
            app.run("tool.select", json!({ "tool": tool })).unwrap();
            app.run("select.anchors", json!({"id": s.rect, "anchors": [[0, 1]]})).unwrap();
        }));
        rows.push(row(
            format!("{tool} with the rectangle"),
            move |app| {
                let s = scene(app);
                app.run("tool.select", json!({ "tool": tool })).unwrap();
                select(app, &[s.rect]);
            },
            &["editPath", "fill", "stroke"],
            &["duplicate", "offsetPath", "simplify", "recolor", "lock"],
        ));
    }
    rows.push(without("the Line Segment tool with a rectangle", |app| {
        let s = scene(app);
        app.run("tool.select", json!({"tool": "lineSegment"})).unwrap();
        select(app, &[s.rect]);
    }));
    // The Smooth tool's bar is for a path it can smooth.
    let smooth = |ids: fn(u64, u64, u64) -> Vec<u64>| {
        move |app: &mut VectorcraftApp| {
            let path = id(app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 120, "height": 80})).unwrap());
            let line = id(app.run("shape.line", json!({"x1": 150, "y1": 200, "x2": 300, "y2": 240})).unwrap());
            let text = id(app.run("text.create", json!({"x": 220, "y": 60, "text": "Type"})).unwrap());
            app.run("tool.select", json!({"tool": "smooth"})).unwrap();
            select(app, &ids(path, line, text));
        }
    };
    rows.push(without("the Smooth tool with nothing", smooth(|_, _, _| vec![])));
    rows.push(without("the Smooth tool with a straight line", smooth(|_, l, _| vec![l])));
    rows.push(without("the Smooth tool with type", smooth(|_, _, t| vec![t])));
    rows.push(row(
        "the Smooth tool with a path",
        smooth(|p, _, _| vec![p]),
        &["fidelity", "smoothToolOptions"],
        &["fill", "stroke", "recolor", "lock", "duplicate", "editPath", "offsetPath", "simplify", "smooth"],
    ));
    rows.push(row("the Smooth tool with a path and a line", smooth(|p, l, _| vec![p, l]), &["fidelity"], &[]));
    // The Free Transform and Dimension tools' bars show the tool's own options for any selection. The Objects on Path
    // tool shows none for art that is not an Objects on Path group.
    const OPTION_BARS: [(&str, &[&str]); 3] =
        [("freeTransform", &["constrain", "transformMode"]), ("dimension", &["dimensionType", "dimensionToolOptions"]), ("objectsOnPath", &[])];
    for (tool, options) in OPTION_BARS {
        for (what, pick) in picks {
            let case = format!("the {tool} tool with {what}");
            let setup = move |app: &mut VectorcraftApp| {
                let s = scene(app);
                app.run("tool.select", json!({ "tool": tool })).unwrap();
                select(app, &pick(&s));
            };
            if what == "nothing" || options.is_empty() {
                rows.push(without(case, setup));
            } else {
                rows.push(
                    row(
                        case,
                        setup,
                        options,
                        &["fill", "stroke", "recolor", "lock", "duplicate", "editPath", "group", "detachFromPath", "expandObjectsOnPath"],
                    )
                    .fonts(false),
                );
            }
        }
    }
    // A blank canvas offers Draw and Place Image under a selection tool; ruler guides are not artwork.
    for tool in ["selection", "directSelection", "groupSelection"] {
        rows.push(row(
            format!("a blank canvas with {tool}"),
            move |app| {
                app.run("tool.select", json!({ "tool": tool })).unwrap();
            },
            &["Draw (Pencil)", "Place Image"],
            &["fill", "stroke", "recolor", "lock", "duplicate"],
        ));
    }
    for tool in ["pen", "rectangle", "type"] {
        rows.push(without(format!("a blank canvas with {tool}"), move |app| {
            app.run("tool.select", json!({ "tool": tool })).unwrap();
        }));
    }
    rows.push(without("artwork with nothing selected", |app| {
        let r = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
        select(app, &[r]);
        select(app, &[]);
    }));
    rows.push(row(
        "a ruler guide is not artwork",
        |app| {
            let r = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
            select(app, &[r]);
            app.run("edit.clear", json!({})).unwrap();
            app.run("guide.add", json!({"pos": 50})).unwrap();
        },
        &["Draw (Pencil)"],
        &[],
    ));
    check(rows);

    // The blank canvas bar hangs under the active artboard.
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let board = app.session.active().unwrap().doc.artboards[0].rect;
    let o = offer(&mut app).expect("the blank canvas offers actions");
    assert!(
        !o.anchor.is_empty()
            && o.anchor.iter().all(|p| p.x >= board.x0 - 1.0 && p.x <= board.x1 + 1.0 && p.y >= board.y0 - 1.0 && p.y <= board.y1 + 1.0),
        "{:?} under {board:?}",
        o.anchor
    );

    // The Artboard tool offers the artboards' actions under the selected one, the Selection tool the object's.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let labels = |app: &mut VectorcraftApp| offer(app).map(|o| o.actions.iter().map(|a| a.0).collect::<Vec<_>>()).unwrap_or_default();
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 1);
    assert_eq!(labels(&mut app), ["Resize", "Duplicate", "Rearrange", "Export"]);
    let b = app.session.active().unwrap().doc.artboards[1].rect;
    let o = offer(&mut app).unwrap();
    assert!(
        !o.anchor.is_empty() && o.anchor.iter().all(|p| p.x >= b.x0 - 1.0 && p.x <= b.x1 + 1.0 && p.y >= b.y0 - 1.0 && p.y <= b.y1 + 1.0),
        "{:?} on artboard 2 {b:?}",
        o.anchor
    );
    app.select_tool("selection");
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    assert_eq!(labels(&mut app), ["Edit Path", "Offset Path", "Simplify", "Duplicate"]);
    // One artboard, selected: Rearrange places it.
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.select_tool("artboard");
    assert_eq!(labels(&mut app), ["Resize", "Duplicate", "Rearrange", "Export"]);
}

/// Three 200 by 100 pt artboards with the Artboard tool, `selected` selected.
fn rearrange_app(selected: serde_json::Value) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    app.session.set_tool_option("selected", &selected);
    app
}

fn artboard_rects(app: &VectorcraftApp) -> Vec<craft_geom::Rect> {
    app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect()
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Opens Rearrange for the selected artboards and presses OK with one row 10 pt apart, inside `rig`.
fn confirm_rearrange(rig: &mut Rig) {
    use crate::dialogs::rearrange_artboards::{PLACE_HINT, RearrangeArtboardsDialog};
    rig.run_fired();
    let mut app = rig.app();
    crate::panels::artboards::open_rearrange_selected(&mut app);
    let id = app.dialogs().and_then(|d| d.with(|h| h.open_dialogs().last().map(|o| o.id))).expect("Rearrange opens");
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<RearrangeArtboardsDialog>()));
    crate::tests::picks::answer_dialog(&mut app, id, &[("layout", json!("row")), ("spacing", json!(10))], true);
    assert!(app.ui.rearrange_placement.is_some() && app.ui.status == PLACE_HINT, "{}", app.ui.status);
}

/// Rearrange for the selected artboards, confirmed, waits for a click: the grid's outline follows
/// the pointer, and a press on the canvas puts the selected artboards' grid there with its top-left
/// at the press, as one undo step, leaving the other artboards and giving the tool no press. Esc
/// cancels a waiting one, and so does another tool, with nothing moved.
#[test]
fn rearrange_places_the_selected_artboards_where_the_canvas_is_clicked() {
    use crate::dialogs::rearrange_artboards::{PLACE_HINT, placement_overlays};
    let mut app = rearrange_app(json!([0, 2]));
    let (before, steps) = (artboard_rects(&app), undo_steps(&app));
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        let view = rig.app().canvas_view().expect("the canvas is laid out");
        let at = view.rect.center() + vec2(-150.0, -120.0);
        let doc = view.to_doc(at);

        // Esc: nothing moves.
        confirm_rearrange(rig);
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        rig.fx.key(Key::Escape, Modifiers::NONE);
        rig.run_fired();
        assert!(rig.app().ui.rearrange_placement.is_none(), "Esc cancels");
        assert_ne!(rig.app().ui.status, PLACE_HINT);
        // Another tool: nothing moves.
        confirm_rearrange(rig);
        rig.app().select_tool("selection");
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        assert!(rig.app().ui.rearrange_placement.is_none(), "another tool cancels");
        {
            let app = rig.app();
            assert_eq!((artboard_rects(&app), undo_steps(&app)), (before.clone(), steps));
        }

        rig.app().select_tool("artboard");
        rig.app().session.set_tool_option("selected", &json!([0, 2]));
        confirm_rearrange(rig);
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        let outline = placement_overlays(&rig.app());
        assert_eq!(outline.len(), 2, "an outline for each selected artboard");
        rig.fx.click_at(at);
        rig.run_fired();
        let app = rig.app();
        let after = artboard_rects(&app);
        assert_eq!(after.len(), 3, "the Artboard tool made no artboard");
        assert_eq!(after[1], before[1], "artboard 2 is not selected");
        let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
        assert!(near(after[0].x0, doc.x) && near(after[0].y0, doc.y), "{:?} at {doc:?}", after[0]);
        assert!(near(after[2].x0, doc.x + 210.0) && near(after[2].y0, doc.y), "{:?}", after[2]);
        assert_eq!(undo_steps(&app), steps + 1);
        assert!(app.ui.rearrange_placement.is_none() && app.ui.status != PLACE_HINT);
    });
}

/// A waiting Rearrange takes Enter from the keyboard: with the pointer off the canvas, the grid
/// starts at the first selected artboard's top-left, in one undo step. A press with Space held
/// pans and places nothing.
#[test]
fn rearrange_places_the_selected_artboards_with_enter_and_lets_space_pan() {
    let mut app = rearrange_app(json!([2, 0]));
    let (before, steps) = (artboard_rects(&app), undo_steps(&app));
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        confirm_rearrange(rig);
        // Space held: the press pans.
        let at = rig.app().canvas_view().expect("the canvas is laid out").rect.center();
        let origin = |rig: &Rig| rig.app().canvas_view().unwrap().to_screen(Point::ZERO);
        let start = origin(rig);
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let end = at + vec2(30.0, 20.0);
        for ev in [
            key(Key::Space, true),
            egui::Event::PointerMoved(at),
            button(at, true),
            egui::Event::PointerMoved(at.lerp(end, 0.5)),
            egui::Event::PointerMoved(end),
            button(end, false),
        ] {
            rig.fx.frame(vec![ev]);
        }
        rig.fx.frame(vec![key(Key::Space, false)]);
        rig.run_fired();
        assert!(origin(rig) != start, "the Space-drag pans the view");
        {
            let app = rig.app();
            assert!(app.ui.rearrange_placement.is_some(), "a Space-drag places nothing");
            assert_eq!((artboard_rects(&app), undo_steps(&app)), (before.clone(), steps));
        }
        rig.fx.frame(vec![egui::Event::PointerGone]);
        rig.fx.key(Key::Enter, Modifiers::NONE);
        rig.run_fired();
    });
    let after = artboard_rects(&app);
    assert!(app.ui.rearrange_placement.is_none());
    assert_eq!((after[0], after[1]), (before[0], before[1]));
    assert_eq!((after[2].x0, after[2].y0), (before[0].x0 + 210.0, before[0].y0));
    assert_eq!(undo_steps(&app), steps + 1);
}

/// Once a pen has been seen, a finger press on the canvas navigates and does not place a waiting
/// Rearrange: the finger's drag pans the view while the artboards and the history stay as they
/// were. A mouse click then places it.
#[test]
fn rearrange_is_not_placed_by_a_finger_once_a_pen_was_seen() {
    use crate::touch::{Source, set_pen_seen, set_source};
    let mut app = rearrange_app(json!([1]));
    let (before, steps) = (artboard_rects(&app), undo_steps(&app));
    let (touched, panned) = on_canvas(&mut app, |rig| {
        rig.fx.settle();
        confirm_rearrange(rig);
        let at = rig.app().canvas_view().expect("the canvas is laid out").rect.center() + vec2(40.0, 30.0);
        let origin = |rig: &Rig| rig.app().canvas_view().unwrap().to_screen(Point::ZERO);
        let start = origin(rig);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let end = at + vec2(60.0, 40.0);
        // The platform says a finger drives the pointer once a pen has been seen.
        set_source(Source::Pen);
        set_source(Source::Finger);
        for ev in [
            egui::Event::PointerMoved(at),
            button(at, true),
            egui::Event::PointerMoved(at.lerp(end, 0.5)),
            egui::Event::PointerMoved(end),
            button(end, false),
        ] {
            rig.fx.frame(vec![ev]);
        }
        rig.run_fired();
        let touched = {
            let app = rig.app();
            (app.ui.rearrange_placement.is_some(), artboard_rects(&app), undo_steps(&app))
        };
        let panned = origin(rig) != start;
        // The mouse, with the pen still seen.
        set_source(Source::Mouse);
        rig.fx.click_at(at);
        rig.run_fired();
        set_pen_seen(false);
        (touched, panned)
    });
    assert_eq!(touched, (true, before.clone(), steps), "the finger navigates");
    assert!(panned, "the finger pans the view");
    assert!(app.ui.rearrange_placement.is_none(), "the mouse places it");
    assert_ne!(artboard_rects(&app), before);
    assert_eq!(undo_steps(&app), steps + 1);
}

/// A waiting Rearrange is dropped when its artboards change places in the list before the click,
/// so the click moves no artboard the tool did not select.
#[test]
fn rearrange_waiting_for_a_click_is_dropped_when_its_artboards_are_reordered() {
    use crate::dialogs::rearrange_artboards::PLACE_HINT;
    let mut app = rearrange_app(json!([0]));
    on_canvas(&mut app, |rig| {
        rig.fx.settle();
        confirm_rearrange(rig);
        rig.app().run("artboard.reorder", json!({"index": 2, "to": 0})).unwrap();
        let before = artboard_rects(&rig.app());
        let at = rig.app().canvas_view().unwrap().rect.center();
        rig.fx.click_at(at);
        rig.run_fired();
        let app = rig.app();
        assert!(app.ui.rearrange_placement.is_none() && app.ui.status != PLACE_HINT);
        assert_eq!(artboard_rects(&app), before);
    });
}

/// A Rearrange placement that moves nothing says the artboard is locked only when every selected
/// artboard is locked; a locked artboard beside one already in its cell leaves no such message.
#[test]
fn rearrange_says_locked_only_when_every_selected_artboard_is_locked() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let layout = json!({"layout": "row", "spacing": 10});
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "artboardLayout": layout})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    app.select_tool("artboard");
    for (selected, status) in [(json!([0, 1]), ""), (json!([0]), "the artboard is locked")] {
        app.session.set_tool_option("selected", &selected);
        // The status the placement leaves as the canvas takes Enter.
        let placed = on_canvas(&mut app, |rig| {
            rig.fx.settle();
            confirm_rearrange(rig);
            rig.fx.frame(vec![egui::Event::PointerGone]);
            rig.fx.key(Key::Enter, Modifiers::NONE);
            let placed = rig.app().ui.status.clone();
            rig.run_fired();
            placed
        });
        assert!(app.ui.rearrange_placement.is_none(), "{selected}");
        assert_eq!(placed, status, "{selected}");
    }
}

/// Where [`rearrange_is_not_placed_by_a_press_on_a_panel_over_the_canvas`] floats its panel.
const PANEL_OVER_CANVAS: Rect = Rect::from_min_max(Pos2::new(300.0, 250.0), Pos2::new(420.0, 370.0));

/// A press on a panel floating over the canvas does not place a waiting Rearrange; a press on the
/// open canvas does.
#[test]
fn rearrange_is_not_placed_by_a_press_on_a_panel_over_the_canvas() {
    let mut app = rearrange_app(json!([0]));
    let (before, steps) = (artboard_rects(&app), undo_steps(&app));
    let show = |app: &mut VectorcraftApp, ui: &mut Ui| {
        canvas::show(app, ui);
        egui::Area::new(egui::Id::unique("panel over the canvas")).fixed_pos(PANEL_OVER_CANVAS.min).show(ui.ctx(), |ui| {
            ui.allocate_exact_size(PANEL_OVER_CANVAS.size(), egui::Sense::click_and_drag());
        });
    };
    let on_panel = driven(&mut app, CANVAS_ROOM, show, |rig| {
        rig.fx.settle();
        confirm_rearrange(rig);
        assert!(rig.app().canvas_view().expect("the canvas is laid out").rect.contains_rect(PANEL_OVER_CANVAS));
        rig.fx.click_at(PANEL_OVER_CANVAS.center());
        rig.run_fired();
        let on_panel = {
            let app = rig.app();
            (app.ui.rearrange_placement.is_some(), artboard_rects(&app), undo_steps(&app))
        };
        rig.fx.click_at(PANEL_OVER_CANVAS.left_top() - vec2(40.0, 40.0));
        rig.run_fired();
        on_panel
    });
    assert_eq!(on_panel, (true, before.clone(), steps), "the press is the panel's");
    assert!(app.ui.rearrange_placement.is_none(), "placed on the open canvas");
    assert_ne!(artboard_rects(&app), before);
    assert_eq!(undo_steps(&app), steps + 1);
}

/// The early-exit walk gives the count's answer for every selection: empty, one object, paths only,
/// images only, images with paths or type, an id selected twice, anchors picked out, and ids with no
/// object.
#[test]
fn images_with_other_art_matches_the_image_count() {
    let mut app = app();
    let dir = crate::tests_folder::Folder::new("ui-taskbar-mixed");
    let img = place_image(&mut app, &dir);
    let img2 = place_image(&mut app, &dir);
    let a = id(app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 40, "height": 40})).unwrap());
    let b = id(app.run("shape.rectangle", json!({"x": 30, "y": 210, "width": 40, "height": 40})).unwrap());
    let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello"})).unwrap());
    let stale = 1_000_000;
    assert!(app.session.active().unwrap().doc.node(NodeId(stale)).is_none());
    let cases: [(&[u64], &[u64], bool); 17] = [
        (&[], &[], false),
        (&[a], &[], false),
        (&[img], &[], false),
        (&[a, b], &[], false),
        (&[img, img2], &[], false),
        (&[img, a], &[], true),
        (&[a, img], &[], true),
        (&[a, b, img], &[], true),
        (&[img, t], &[], true),
        (&[img, img], &[], false),
        (&[img, img, a], &[], true),
        (&[img, a], &[a], true),
        (&[a, b], &[a, b], false),
        (&[img, stale], &[], true),
        (&[img, img2, stale], &[], true),
        (&[a, stale], &[], false),
        (&[stale, stale], &[], false),
    ];
    for (ids, anchors, mixed) in cases {
        set_selection(&mut app, ids, anchors);
        let st = app.session.active().unwrap();
        assert_eq!(mixed_by_count(st), mixed, "{ids:?} with anchors on {anchors:?}: the count");
        assert_eq!(images_with_other_art(st, &mut None), mixed, "{ids:?} with anchors on {anchors:?}");
    }
}

/// The answer is kept while the document's revision is unchanged, and worked out again after a change.
#[test]
fn images_with_other_art_is_kept_for_the_revision() {
    let mut app = app();
    let dir = crate::tests_folder::Folder::new("ui-taskbar-mixed-kept");
    let img = place_image(&mut app, &dir);
    let a = id(app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 40, "height": 40})).unwrap());
    let b = id(app.run("shape.rectangle", json!({"x": 30, "y": 210, "width": 40, "height": 40})).unwrap());
    select(&mut app, &[img, a]);
    let mut memo = None;
    assert!(images_with_other_art(app.session.active().unwrap(), &mut memo));
    // Changing the objects behind the revision's back shows the kept answer is used.
    app.session.active_mut().unwrap().selection.objects = vec![NodeId(a), NodeId(b)];
    assert!(images_with_other_art(app.session.active().unwrap(), &mut memo), "the revision's answer is kept");
    select(&mut app, &[a, b]);
    assert!(!images_with_other_art(app.session.active().unwrap(), &mut memo), "a new revision works it out again");
    select(&mut app, &[b, img]);
    assert!(images_with_other_art(app.session.active().unwrap(), &mut memo));
}

#[test]
fn type_converts_between_point_and_area_type() {
    let mut app = app();
    let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello"})).unwrap());
    select(&mut app, &[t]);
    let text_kind = |app: &VectorcraftApp| match kind(app, t) {
        NodeKind::Text(t) => t.kind.clone(),
        other => panic!("{other:?}"),
    };
    click(&mut app, "Convert To Area Type");
    assert!(matches!(text_kind(&app), TextKind::Area { .. }));
    let o = offer(&mut app).unwrap();
    assert!(shows(&o, "Convert To Point Type") && !shows(&o, "Convert To Area Type"));
    click(&mut app, "Convert To Point Type");
    assert!(matches!(text_kind(&app), TextKind::Point));
}

/// With the Direct Selection tool, the bar's Smooth and Simplify open their sliders and change
/// nothing until the slider is confirmed (#6784).
#[test]
fn direct_selection_smooth_opens_the_smooth_slider() {
    let kind = |name: &str| if name == "Smooth" { StripKind::Smooth } else { StripKind::Simplify };
    let is_open = |app: &VectorcraftApp, name: &str| app.object_dialogs.strip.as_ref().is_some_and(|s| s.kind == kind(name));
    for name in ["Smooth", "Simplify"] {
        let mut app = app();
        // A jagged line of 40 anchor points, which Smooth changes at its opening level.
        let anchors_in: Vec<_> = (0..40).map(|i| json!({"x": 50 + i * 5, "y": 150 + (i % 2) * 6})).collect();
        let line = id(app.run("path.create", json!({"anchors": anchors_in})).unwrap());
        app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
        select(&mut app, &[line]);
        let before = anchors(&app, line);
        let undo = app.session.active().unwrap().history.undo.len();
        on_canvas(&mut app, |rig| {
            rig.click(name);
            assert!(is_open(&rig.app(), name), "{name} opens its slider");
            assert_eq!(rig.app().session.active().unwrap().history.undo.len(), undo, "{name} adds no undo step before it is confirmed");
            rig.fx.key(Key::Escape, Modifiers::NONE);
            rig.fx.settle();
            assert!(!is_open(&rig.app(), name), "Escape cancels the {name} slider");
        });
        assert_eq!(anchors(&app, line), before, "{name}: canceling leaves the path as it was");
        if name != "Smooth" {
            continue;
        }
        // Opening Smooth starts at level 0 (untouched), so confirming immediately records no undo step.
        on_canvas(&mut app, |rig| {
            rig.click(name);
            rig.fx.key(Key::Enter, Modifiers::NONE);
            rig.fx.settle();
            assert!(!is_open(&rig.app(), name), "Enter closes the {name} slider");
        });
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "confirming at level 0 records no undo step");
        assert_eq!(anchors(&app, line), before, "opening and confirming at level 0 leaves the path untouched");
        // After applying Auto-Smooth and confirming, the slider smooths the path as one undo step.
        on_canvas(&mut app, |rig| {
            rig.click(name);
            rig.click("Auto-Smooth");
            rig.fx.key(Key::Enter, Modifiers::NONE);
            rig.fx.settle();
            assert!(!is_open(&rig.app(), name), "Enter keeps the {name} slider's result");
        });
        let history = &app.session.active().unwrap().history.undo;
        assert_eq!(history.len(), undo + 1, "one undo step");
        assert_ne!(history.last().unwrap().label, "Convert Anchor Points");
        assert_ne!(anchors(&app, line), before, "Smooth changes the path's curvature");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(anchors(&app, line), before, "undo restores the path");
    }
}

/// Each basic shape tool, just after it draws a shape, shows Edit Path, Fill, Stroke and Shape Properties
/// for it. The bar leaves out the selection tools' Duplicate, Offset Path, Simplify, Recolor Artwork and
/// Lock, and shows nothing during the drag that draws the shape.
#[test]
fn shape_tools_show_edit_path_paint_and_properties_after_drawing() {
    let mut app = app();
    for (i, (tool, heading)) in SHAPE_TOOLS.into_iter().enumerate() {
        let x = 30.0 + 70.0 * i as f64;
        let shown_mid_drag = drag_with(&mut app, tool, (x, 60.0), (x + 50.0, 120.0));
        assert!(!shown_mid_drag, "{tool}: no bar while the shape is dragged out");
        assert_eq!(app.session.tool_id(), tool);
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 1, "{tool} drew and selected a shape");
        let shape = st.selection.objects[0].0;
        let o = offer(&mut app).unwrap_or_else(|| panic!("{tool}: the bar shows"));
        for what in ["editPath", "fill", "stroke", "shapeProperties"] {
            assert!(offers(&o, what), "{tool}: {what} in {:?}", names_of(&o));
        }
        for what in ["duplicate", "offsetPath", "simplify", "recolor", "lock"] {
            assert!(!offers(&o, what), "{tool}: {what} is left out of {:?}", names_of(&o));
        }
        on_canvas(&mut app, |rig| {
            assert!(rig.target("More Options").is_some(), "{tool}: More Options");
            rig.click("Shape Properties");
            assert!(rig.has_text(heading), "{tool}: {heading}");
        });
        assert!(!locked(&app, shape), "{tool}: the button doesn't lock the shape");
    }
}

/// A basic shape tool's bar follows the selection: Shape Properties shows the shape drawn last, edits
/// it with Undo restoring it, and after an Undo of the drawing shows the shape selected then. Fill
/// makes the Fill active, Stroke the Stroke, and Edit Path switches to the Direct Selection tool.
#[test]
fn shape_tool_bar_retargets_after_another_shape_and_undo() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "ellipse"})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60, "radius": 10})).unwrap());
    let corners = |app: &VectorcraftApp| match live(app, rect) {
        vectorcraft_doc::LiveShape::Rectangle { radii, .. } => radii,
        l => panic!("{l:?}"),
    };
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        assert!(rig.has_text("Rectangle Properties:"));
        rig.type_into("10 pt", "20");
    });
    assert_eq!(corners(&app), [20.0; 4]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(corners(&app), [10.0; 4]);

    let ellipse = id(app.run("shape.ellipse", json!({"x": 200, "y": 40, "width": 80, "height": 60})).unwrap());
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        assert!(rig.has_text("Ellipse Properties:") && !rig.has_text("Rectangle Properties:"));
    });
    app.run("edit.undo", json!({})).unwrap();
    assert!(app.session.active().unwrap().doc.node(NodeId(ellipse)).is_none(), "the ellipse is undone");
    let selected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|i| i.0).collect();
    if selected == [rect] {
        assert!(offer(&mut app).is_some(), "the rectangle selected again: the bar");
    } else {
        assert!(offer(&mut app).is_none(), "{selected:?}: no bar");
        select(&mut app, &[rect]);
    }
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        assert!(rig.has_text("Rectangle Properties:") && !rig.has_text("Ellipse Properties:"));
    });

    app.session.fill_active = false;
    click(&mut app, "Fill");
    assert!(app.session.fill_active, "Fill makes the Fill active");
    click(&mut app, "Stroke");
    assert!(!app.session.fill_active, "Stroke makes the Stroke active");
    assert_eq!(app.session.tool_id(), "ellipse");
    click(&mut app, "Edit Path");
    assert_eq!(app.session.tool_id(), "directSelection");
}

/// Two squares on a line's path: their Objects on Path group, which is selected, and the squares.
fn objects_on_path(app: &mut VectorcraftApp) -> (u64, [u64; 2]) {
    let line = id(app.run("shape.line", json!({"x1": 40, "y1": 120, "x2": 300, "y2": 120})).unwrap());
    let square = |app: &mut VectorcraftApp, x: u32| id(app.run("shape.rectangle", json!({"x": x, "y": 40, "width": 20, "height": 20})).unwrap());
    let members = [square(app, 60), square(app, 120)];
    select(app, &members);
    (id(app.run("object.objectsOnPath.attach", json!({"path": line})).unwrap()), members)
}

/// Between the clicks that place a dimension the Dimension tool shows no bar. Choosing the tool again drops the
/// clicks, and the bar is back.
#[test]
fn the_dimension_tool_has_no_bar_between_its_clicks() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[r]);
    app.run("tool.select", json!({"tool": "dimension"})).unwrap();
    assert!(offer(&mut app).is_some(), "the bar shows before the first click");
    for kind in [PointerKind::Down, PointerKind::Up] {
        canvas::dispatch(&mut app, &PointerEvent::new(kind, 20.0, 20.0), vectorcraft_engine::ViewInfo::default());
    }
    assert!(app.session.tool_busy(), "the first point waits for the second");
    assert!(!app.session.active().unwrap().selection.is_empty(), "the rectangle stays selected");
    assert!(offer(&mut app).is_none(), "no bar between the clicks");
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    app.run("tool.select", json!({"tool": "dimension"})).unwrap();
    assert!(offer(&mut app).is_some(), "the bar is back");
}

/// The Objects on Path tool's bar offers Expand for a selected Objects on Path group, and Detach once an object of the
/// group is chosen. Detach takes that object off the path, Expand ends the group's link to its path, and Tool
/// Options… opens the tool's options.
#[test]
fn the_objects_on_path_bar_detaches_expands_and_opens_tool_options() {
    let mut app = app();
    let (group, members) = objects_on_path(&mut app);
    app.run("tool.select", json!({"tool": "objectsOnPath"})).unwrap();
    select(&mut app, &[group]);
    let o = offer(&mut app).expect("the bar shows");
    assert!(shows(&o, "Expand") && !shows(&o, "Detach"), "no object is chosen: {:?}", names_of(&o));
    on_canvas(&mut app, |rig| {
        click_in_bar(rig, "Tool Options…");
        assert!(dialog_open(rig, crate::dialogs::objects_on_path_options::KIND), "the Objects on Path tool's options");
    });
    let on_path = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        st.doc.node(NodeId(group)).and_then(|g| g.extras().objects_on_path.as_deref().map(|r| r.members.iter().map(|m| m.id.0).collect::<Vec<_>>()))
    };
    assert_eq!(on_path(&app), Some(members.to_vec()));

    let mut app = self::app();
    let (group, members) = objects_on_path(&mut app);
    app.run("object.objectsOnPath.selectMember", json!({"member": members[0]})).unwrap();
    app.run("tool.select", json!({"tool": "objectsOnPath"})).unwrap();
    on_canvas(&mut app, |rig| click_in_bar(rig, "Detach"));
    let st = app.session.active().unwrap();
    let left = st.doc.node(NodeId(group)).unwrap().extras().objects_on_path.as_deref().map(|r| r.members.iter().map(|m| m.id.0).collect::<Vec<_>>());
    assert_eq!(left, Some(vec![members[1]]), "the chosen square is off the path");
    assert_eq!(st.selection.objects, [NodeId(members[0])], "the detached square is selected");

    select(&mut app, &[group]);
    on_canvas(&mut app, |rig| click_in_bar(rig, "Expand"));
    let linked = app.session.active().unwrap().doc.node(NodeId(group)).is_some_and(|g| g.extras().objects_on_path.is_some());
    assert!(!linked, "the group no longer follows its path");
}

/// After a switch to another document and back, the task bar shows the actions for the active
/// document's selection: an open path's Join in the first, a rectangle's Shape Properties in the second.
#[test]
fn the_task_bar_follows_the_active_document() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    assert!(shows(&offer(&mut app).unwrap(), "Join"));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[rect]);
    let o = offer(&mut app).unwrap();
    assert!(!shows(&o, "Join") && shows(&o, "Duplicate"), "{:?}", names_of(&o));
    app.session.set_active(0);
    assert!(shows(&offer(&mut app).unwrap(), "Join"));
    app.session.set_active(1);
    assert!(!shows(&offer(&mut app).unwrap(), "Join"));
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        assert!(rig.has_text("Rectangle Properties:"));
    });
    assert!(!locked(&app, rect), "the button doesn't lock the shape");
}

/// The layers of [`windows_and_bar`]: the first window, the second window and the bar.
fn window_and_bar_layers() -> [egui::LayerId; 3] {
    ["First", "Second", "Task Bar"].map(|name| egui::LayerId::new(egui::Order::Middle, egui::Id::unique(name)))
}

/// The [`window_and_bar_layers`] from back to front.
fn window_and_bar_order(panel: &crate::tests::panel_harness::Panel) -> Vec<egui::LayerId> {
    let layers = window_and_bar_layers();
    panel.ctx().memory(|m| m.layer_ids().filter(|layer| layers.contains(layer)).collect())
}

/// Two floating windows, the second in front, and a bar over parts of both that shows once the cell is set.
fn windows_and_bar() -> (crate::tests::panel_harness::Panel, Rc<std::cell::Cell<bool>>) {
    let WindowsAndBar { panel, visible, .. } = windows_and_bar_in(None);
    (panel, visible)
}

/// The windows and the bar of [`windows_and_bar_in`].
struct WindowsAndBar {
    panel: crate::tests::panel_harness::Panel,
    /// Whether the bar shows.
    visible: Rc<std::cell::Cell<bool>>,
    /// Whether the second window shows.
    second_open: Rc<std::cell::Cell<bool>>,
    /// The names of the windows whose control was clicked, in order.
    clicked: Rc<std::cell::RefCell<Vec<&'static str>>>,
}

/// [`windows_and_bar`] with the layer the bar's canvas is drawn in (none: the main window's).
fn windows_and_bar_in(host: Option<egui::LayerId>) -> WindowsAndBar {
    let [first, second, bar] = window_and_bar_layers();
    let visible = Rc::new(std::cell::Cell::new(false));
    let show_bar = visible.clone();
    let second_open = Rc::new(std::cell::Cell::new(true));
    let show_second = second_open.clone();
    let clicked = Rc::new(std::cell::RefCell::new(Vec::new()));
    let clicks = clicked.clone();
    let mut was_visible = false;
    let mut panel = crate::tests::panel_harness::Panel::showing(app(), move |_, ui| {
        if show_bar.get() {
            let pressed = canvas::task_bar::pressed_layer(ui.ctx());
            let shown = egui::Area::new(bar.id).order(bar.order).fixed_pos(egui::pos2(250., 200.)).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(vec2(300., 80.), egui::Sense::click());
            });
            let host = host.unwrap_or(ui.layer_id());
            canvas::task_bar::place_among_windows(ui.ctx(), shown.response.layer_id, host, !was_visible, pressed);
        }
        was_visible = show_bar.get();
        for (name, layer, at) in [("First", first, egui::pos2(50., 50.)), ("Second", second, egui::pos2(150., 100.))] {
            if layer == second && !show_second.get() {
                continue;
            }
            egui::Window::new(name).id(layer.id).fixed_pos(at).fixed_size(vec2(250., 180.)).show(ui.ctx(), |ui| {
                // One control fills the window.
                if ui.allocate_exact_size(vec2(240., 150.), egui::Sense::click()).1.clicked() {
                    clicks.borrow_mut().push(name);
                }
            });
        }
    });
    panel.room(CANVAS_ROOM).frame();
    panel.frame();
    assert_eq!(window_and_bar_order(&panel), vec![first, second]);
    WindowsAndBar { panel, visible, second_open, clicked }
}

/// A newly visible bar stays below the floating windows in the order the user left them.
#[test]
fn dialogs_keep_their_order_when_the_task_bar_appears() {
    let [first, second, bar] = window_and_bar_layers();
    let (mut panel, visible) = windows_and_bar();
    // Press the exposed part of the first window to bring it above the second.
    panel.click_at(egui::pos2(80., 80.));
    panel.frame();
    assert_eq!(window_and_bar_order(&panel), vec![second, first]);
    visible.set(true);
    panel.frame();
    panel.frame();
    panel.frame();
    assert_eq!(window_and_bar_order(&panel), vec![bar, second, first]);
    // A later press on the exposed part of the bar brings it to the front.
    panel.click_at(egui::pos2(500., 240.));
    panel.frame();
    assert_eq!(window_and_bar_order(&panel), vec![second, first, bar]);
}

/// A press in the frame the bar appears, or in the next one, brings the rear window it hits above the other window and
/// the bar. The first frame of a new bar measures it unseen, so a press where it will show leaves it below the windows
/// until a frame has drawn it. The next press brings it above both.
#[test]
fn a_press_while_the_task_bar_appears_keeps_its_target_in_front() {
    let [first, second, bar] = window_and_bar_layers();
    let (rear_window, bar_only) = (egui::pos2(80., 80.), egui::pos2(500., 240.));
    for (frames_before, at, expected) in [
        (0, rear_window, vec![bar, second, first]),
        (1, rear_window, vec![bar, second, first]),
        (1, bar_only, vec![bar, first, second]),
        (2, bar_only, vec![first, second, bar]),
    ] {
        let (mut panel, visible) = windows_and_bar();
        visible.set(true);
        for _ in 0..frames_before {
            panel.frame();
        }
        panel.click_at_next_frame(at);
        for _ in 0..3 {
            panel.frame();
        }
        assert_eq!(window_and_bar_order(&panel), expected, "press at {at:?} after {frames_before} frames of the bar");
    }
}

/// A press on a window at the place where a bar that was in front returns in the same frame goes to the window.
#[test]
fn a_press_where_the_task_bar_returns_goes_to_the_window() {
    let [first, second, bar] = window_and_bar_layers();
    let WindowsAndBar { mut panel, visible, clicked, .. } = windows_and_bar_in(None);
    visible.set(true);
    panel.frame();
    panel.frame();
    panel.click_at(egui::pos2(500., 240.));
    panel.frame();
    assert_eq!(window_and_bar_order(&panel), vec![first, second, bar]);
    visible.set(false);
    panel.frame();
    panel.frame();
    visible.set(true);
    assert!(clicked.borrow().is_empty());
    // The second window and the returning bar both cover this point.
    panel.click_at_next_frame(egui::pos2(300., 240.));
    for _ in 0..3 {
        panel.frame();
    }
    assert_eq!(*clicked.borrow(), ["Second"], "the window's control takes the click");
    assert_eq!(window_and_bar_order(&panel), vec![bar, first, second]);
}

/// A window the app brings to the front in the frame the bar appears, or in the next one, goes above the other window.
#[test]
fn a_window_raised_while_the_task_bar_appears_comes_to_the_front() {
    let [first, second, bar] = window_and_bar_layers();
    for frames_before in [0, 1] {
        let (mut panel, visible) = windows_and_bar();
        visible.set(true);
        for _ in 0..frames_before {
            panel.frame();
        }
        // The raise counts for the frame that runs next, as one made while it runs does.
        panel.ctx().move_to_top(first);
        panel.frame();
        assert_eq!(window_and_bar_order(&panel), vec![bar, second, first], "raised after {frames_before} frames of the bar");
    }
}

/// The bar of a document in a floating window stays right above that window: it goes below the windows in front, and a
/// press that brings its window to the front leaves the bar over it.
#[test]
fn the_task_bar_of_a_floating_window_stays_right_above_that_window() {
    let [first, second, bar] = window_and_bar_layers();
    for (host, expected) in [(first, vec![first, bar, second]), (second, vec![first, second, bar])] {
        let WindowsAndBar { mut panel, visible, .. } = windows_and_bar_in(Some(host));
        visible.set(true);
        for frame in 0..3 {
            panel.frame();
            assert_eq!(window_and_bar_order(&panel), expected, "frame {frame} of the bar over {host:?}");
        }
        // Only the first window covers this point.
        panel.click_at(egui::pos2(80., 80.));
        panel.frame();
        let pressed = if host == first { vec![second, first, bar] } else { vec![second, bar, first] };
        assert_eq!(window_and_bar_order(&panel), pressed, "the first window pressed, the bar over {host:?}");
    }
}

/// A press on the bar of a document in a floating window brings that window to the front, below its bar.
#[test]
fn a_press_on_the_task_bar_of_a_floating_window_raises_that_window() {
    let [first, second, bar] = window_and_bar_layers();
    // Only the bar covers this point.
    let at = egui::pos2(500., 240.);
    for (host, other) in [(first, second), (second, first)] {
        let WindowsAndBar { mut panel, visible, .. } = windows_and_bar_in(Some(host));
        visible.set(true);
        panel.frame();
        panel.frame();
        assert_eq!(panel.ctx().layer_id_at(at), Some(bar));
        panel.click_at(at);
        panel.frame();
        assert_eq!(window_and_bar_order(&panel), vec![other, host, bar], "the bar over {host:?} pressed");
    }
}

/// A window that closes in the frame the bar appears, or in the next one, takes no more presses after that frame.
#[test]
fn a_window_that_closes_while_the_task_bar_appears_stays_closed() {
    let [_, second, _] = window_and_bar_layers();
    // Only the second window covers this point.
    let at = egui::pos2(380., 120.);
    for frames_before in [0, 1] {
        let WindowsAndBar { mut panel, visible, second_open, .. } = windows_and_bar_in(None);
        assert_eq!(panel.ctx().layer_id_at(at), Some(second));
        visible.set(true);
        for _ in 0..frames_before {
            panel.frame();
        }
        second_open.set(false);
        panel.frame();
        assert_ne!(panel.ctx().layer_id_at(at), Some(second), "closed after {frames_before} frames of the bar");
    }
}

/// A bar that comes back after the Home screen, which draws no canvas, goes below the floating windows too.
#[test]
fn the_task_bar_returns_below_the_windows_after_the_home_screen() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    let show = |app: &mut VectorcraftApp, ui: &mut Ui| {
        canvas::show(app, ui);
        egui::Area::new(egui::Id::unique("Floating window")).fixed_pos(egui::pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
            ui.allocate_exact_size(vec2(6.0, 6.0), egui::Sense::click());
        });
    };
    driven(&mut app, CANVAS_ROOM, show, |rig| {
        assert!(rig.target(BAR).is_some(), "the bar initially shows");
        let home = crate::menus::home_key(&rig.app());
        rig.app().ui.home = Some(home);
        assert!(rig.target(BAR).is_none(), "the Home screen shows no bar");
        rig.app().ui.home = None;
        assert!(rig.target(BAR).is_some(), "the bar shows with the canvas");
        let front = rig.fx.ctx().memory(|m| {
            m.layer_ids().filter(|layer| layer.order == egui::Order::Middle && m.areas().visible_last_frame(layer)).last().map(|layer| layer.id)
        });
        assert_eq!(front, Some(egui::Id::unique("Floating window")), "the window is in front");
    });
}

/// Draw (Pencil) switches to the Pencil tool; Place Image is offered beside it.
#[test]
fn the_blank_canvas_bar_draws_with_the_pencil_and_places_an_image() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    // PLAN: the pick Place Image runs belongs to the file service sets (fl.A1); only the offer is asserted here.
    assert!(shows(&offer(&mut app).unwrap(), "Place Image"));
    click(&mut app, "Draw (Pencil)");
    assert_eq!(app.session.tool_id(), "pencil");
}

/// A second view of the same document has its own bar. Its chip must not inherit the first view's open palette.
#[test]
fn the_task_bar_paint_palette_stays_with_its_originating_view() {
    let mut app = app();
    let r = id(app.run("shape.rectangle", json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap());
    app.select_tool("selection");
    select(&mut app, &[r]);
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas(&mut app, |rig| {
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some());
        let first = crate::doc_windows::current(&rig.app()).unwrap();
        rig.app().run("window.newWindow", json!({})).unwrap();
        assert!(rig.target("Fill").is_some(), "the second view has a bar");
        assert!(rig.app().ui.paint_popover.is_none());
        crate::doc_windows::show_window(&mut rig.app(), first);
        assert!(rig.target("Fill").is_some(), "the first view's bar returns");
        assert!(rig.app().ui.paint_popover.is_none(), "its old palette stays closed");
    });
}

/// The Fill and Stroke chips show the paints the proxies show: a group's painted art, and "?" where
/// the selected objects' paints differ. A click on a chip shows Swatches wherever it is, closed included.
#[test]
fn the_task_bar_chips_follow_the_proxies_and_show_swatches_anywhere() {
    let mut app = app();
    let mut square = |x: f64, stroke: &str| {
        let r = id(app.run("shape.rectangle", json!({"x": x, "y": 130, "width": 40, "height": 40})).unwrap());
        app.run("paint.setFill", json!({"ids": [r], "color": "#cc3322"})).unwrap();
        app.run("paint.setStroke", json!({"ids": [r], "color": stroke})).unwrap();
        r
    };
    let first = square(160.0, "#2244cc");
    let second = square(220.0, "#22cc44");
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    // Two strokes that differ: "?", as the proxy shows them.
    select(&mut app, &[first, second]);
    let (_, _, _, stroke_mixed) = chip_paints(&app, &ctx);
    assert!(stroke_mixed, "the Stroke chip shows the strokes differ");
    // A group shows its painted art's stroke, as the proxy does.
    select(&mut app, &[first]);
    let (_, blue, _, _) = chip_paints(&app, &ctx);
    select(&mut app, &[second]);
    let (_, green, _, _) = chip_paints(&app, &ctx);
    app.run("paint.setStroke", json!({"ids": [second], "color": "#2244cc"})).unwrap();
    select(&mut app, &[first, second]);
    app.run("object.group", json!({})).unwrap();
    let (_, group, mixed, stroke_mixed) = chip_paints(&app, &ctx);
    assert!(group == blue && group != green && !mixed && !stroke_mixed, "the Stroke chip shows the group's art's stroke");
    // Swatches closed: a click on the Stroke chip shows it.
    app.run("window.panel.close", json!({"panel": "swatches"})).unwrap();
    assert!(!crate::panel_docking::showing(&app.ui, "swatches"));
    click(&mut app, "Stroke");
    assert!(!app.session.fill_active, "the Stroke proxy is in front");
    assert!(crate::panel_docking::showing(&app.ui, "swatches"), "the Swatches panel shows");
}

/// While a Type tool edits type, the Fill chip shows the selected characters' fill, and "?" where
/// their fills differ.
#[test]
fn the_type_tools_fill_chip_shows_the_edited_characters_fill() {
    let mut app = app();
    let t = edited_type(&mut app, "type");
    app.session.set_tool_option("select", &json!({"start": 2, "end": 5}));
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    let fills: Vec<_> = match kind(&app, t) {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.fill.clone())).collect(),
        k => panic!("{k:?}"),
    };
    let [(he, he_fill), (llo, llo_fill)] = &fills[..] else { panic!("{fills:?}") };
    assert_eq!((he.as_str(), llo.as_str()), ("He", "llo"));
    assert_ne!(he_fill, llo_fill);
    let ctx = crate::testing::ui_context();
    let (fill, _, mixed, _) = chip_paints(&app, &ctx);
    assert!(fill == *llo_fill && !mixed, "{fill:?} {mixed}");
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    let (fill, _, mixed, _) = chip_paints(&app, &ctx);
    assert!(fill == *he_fill && !mixed, "{fill:?} {mixed}");
    app.session.set_tool_option("select", &json!({"start": 0, "end": 5}));
    let (_, _, mixed, _) = chip_paints(&app, &ctx);
    assert!(mixed, "the fills differ");
}

/// The task bar shows the selection as it is after an edit and after Undo: Join leaves once the open
/// path is closed and comes back with Undo, and Shape Properties shows a rectangle's new corner radius
/// and then its old one.
#[test]
fn the_task_bar_follows_edits_and_undo() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    assert!(shows(&offer(&mut app).unwrap(), "Join"));
    app.run("path.join", json!({})).unwrap();
    assert!(!shows(&offer(&mut app).unwrap(), "Join"));
    app.run("edit.undo", json!({})).unwrap();
    assert!(shows(&offer(&mut app).unwrap(), "Join"));

    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60, "radius": 10})).unwrap());
    select(&mut app, &[rect]);
    let radius = |app: &mut VectorcraftApp, shown: &str, other: &str| {
        on_canvas(app, |rig| {
            rig.click("Shape Properties");
            assert!(rig.has_text(shown) && !rig.has_text(other), "{shown} replaces {other}");
        })
    };
    radius(&mut app, "10 pt", "20 pt");
    app.run("object.setLiveShape", json!({"radius": 20})).unwrap();
    radius(&mut app, "20 pt", "10 pt");
    app.run("edit.undo", json!({})).unwrap();
    radius(&mut app, "10 pt", "20 pt");
    assert!(!locked(&app, rect), "the button doesn't lock the shape");
}

/// An action turned off in Bar Actions leaves the bar for every selection that offers it, stays listed
/// in Bar Actions, and its Object menu command stays enabled. Toggled, it comes back.
#[test]
fn an_action_turned_off_leaves_the_bar_and_stays_in_its_menu() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    let o = offer(&mut app).unwrap();
    assert!(shows(&o, "Offset Path") && shows(&o, "Join"), "{:?}", names_of(&o));
    show_action(&mut app, "offsetPath", false);
    assert_eq!(crate::menus::checked(&app, "window.taskBar.actions", &json!({"action": "offsetPath"})), Some(false));
    assert_eq!(crate::menus::checked(&app, "window.taskBar.actions", &json!({"action": "join"})), Some(true));
    let o = offer(&mut app).unwrap();
    assert!(!shows(&o, "Offset Path"), "{:?}", names_of(&o));
    assert!(shows(&o, "Join") && shows(&o, "Simplify") && shows(&o, "Edit Path"), "the other actions stay: {:?}", names_of(&o));
    assert!(o.listed.iter().any(|l| l.1 == Some("offsetPath")), "it stays listed in Bar Actions");
    assert!(crate::menus::enabled(&app, "object.path.offsetPath"), "Object › Path › Offset Path… still runs");

    // Another selection that offers the same action leaves it out too: a rectangle.
    let rect = id(app.run("shape.rectangle", json!({"x": 220, "y": 40, "width": 80, "height": 60})).unwrap());
    select(&mut app, &[rect]);
    let o = offer(&mut app).unwrap();
    assert!(!shows(&o, "Offset Path") && shows(&o, "Edit Path"), "{:?}", names_of(&o));

    // Toggled (no `visible`), it shows again.
    assert_eq!(app.run("window.taskBar.actions", json!({"action": "offsetPath"})).unwrap(), json!({"action": "offsetPath", "visible": true}));
    assert!(shows(&offer(&mut app).unwrap(), "Offset Path"));
    // A `visible` of null counts as omitted and toggles too.
    let r = app.run("window.taskBar.actions", json!({"action": "offsetPath", "visible": null})).unwrap();
    assert_eq!(r, json!({"action": "offsetPath", "visible": false}));
}

/// The Fill, Stroke, Recolor Artwork, Lock and Shape Properties chips each turn off on their own: Lock
/// off leaves a basic shape's Shape Properties, and Shape Properties off leaves Lock.
#[test]
fn a_chip_turned_off_leaves_the_bar() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 150, "x2": 200, "y2": 220})).unwrap());
    select(&mut app, &[rect]);
    let o = offer(&mut app).unwrap();
    for what in ["fill", "stroke", "shapeProperties"] {
        assert!(shows(&o, what), "{what}: {:?}", names_of(&o));
    }
    show_action(&mut app, "fill", false);
    show_action(&mut app, "lock", false);
    let o = offer(&mut app).unwrap();
    assert!(!shows(&o, "fill") && shows(&o, "stroke") && shows(&o, "shapeProperties"), "{:?}", names_of(&o));
    select(&mut app, &[line]);
    assert!(!shows(&offer(&mut app).unwrap(), "lock"), "Lock is off");
    show_action(&mut app, "lock", true);
    show_action(&mut app, "shapeProperties", false);
    assert!(shows(&offer(&mut app).unwrap(), "lock"), "Lock is on again");
    select(&mut app, &[rect]);
    assert!(!shows(&offer(&mut app).unwrap(), "shapeProperties"));
}

/// Reset Bar Actions shows every action and chip again and returns the ids it showed.
#[test]
fn reset_bar_actions_shows_every_action_again() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    show_action(&mut app, "simplify", false);
    show_action(&mut app, "duplicate", false);
    show_action(&mut app, "stroke", false);
    let o = offer(&mut app).unwrap();
    assert!(!shows(&o, "Simplify") && !shows(&o, "Duplicate") && !shows(&o, "stroke"), "{:?}", names_of(&o));
    assert_eq!(app.run("window.taskBar.resetActions", json!({})).unwrap(), json!(["duplicate", "simplify", "stroke"]));
    assert!(app.ui.task_bar_hidden_actions.is_empty());
    let o = offer(&mut app).unwrap();
    assert!(shows(&o, "Simplify") && shows(&o, "Duplicate"), "{:?}", names_of(&o));
    assert_eq!(app.run("window.taskBar.resetActions", json!({})).unwrap(), json!([]), "nothing left to show");
}

/// Each of the bar's actions and chips has its own id, and no two actions run the same command with
/// the same tool.
#[test]
fn bar_action_ids_are_distinct() {
    let ids: Vec<&str> = canvas::TASK_BAR_ACTIONS.iter().map(|a| a.0).chain(canvas::TASK_BAR_CHIPS).collect();
    let set: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
    assert_eq!(set.len(), ids.len(), "{ids:?}");
    let runs: std::collections::BTreeSet<(&str, Option<&str>)> = canvas::TASK_BAR_ACTIONS.iter().map(|a| (a.1, a.2)).collect();
    assert_eq!(runs.len(), canvas::TASK_BAR_ACTIONS.len());
}

/// More › Bar Actions and Reset Bar Actions are rows of the bar's More menu; Reset Bar Actions shows
/// an action that was turned off again. The Bar Actions rows run `window.taskBar.actions`, whose
/// effect `an_action_turned_off_leaves_the_bar_and_stays_in_its_menu` covers.
#[test]
fn more_options_bar_actions_turns_an_action_off_and_on() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let line = id(app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap());
    select(&mut app, &[line]);
    show_action(&mut app, "offsetPath", false);
    assert!(!shows(&offer(&mut app).unwrap(), "Offset Path"));
    on_canvas(&mut app, |rig| {
        rig.click("More Options");
        assert!(rig.target("Bar Actions").is_some(), "More lists Bar Actions");
        rig.click("Reset Bar Actions");
    });
    assert!(app.ui.task_bar_hidden_actions.is_empty(), "{:?}", app.ui.task_bar_hidden_actions);
    assert!(shows(&offer(&mut app).unwrap(), "Offset Path"));
}

/// Outside English, a bar's word takes VectorCraft's translation where its catalog has one and the framework's
/// otherwise; a command that does not exist leaves its row to the framework.
#[test]
fn bar_words_keep_the_framework_translation_without_a_catalog_row() {
    use crate::i18n::LangExt as _;
    use craft::i18n::WordSet as _;
    use craft::ui::canvas_controls::CanvasControlWords;
    let word = |id: &str| CanvasControlWords::word(id).unwrap_or_else(|| panic!("no word {id}"));
    let de = crate::i18n::Lang::from_code("de").unwrap();
    let rows = canvas::task_bar::bar_words(de, "Move Bar", "Hide Bar", "window.taskBar.pin", "no.such.command");
    let german = crate::i18n::tr(de, "More Options");
    assert_ne!(german, "More Options", "the German catalog translates More Options");
    assert_eq!(rows.text(word("taskBar.more")), Some(german));
    assert_eq!(rows.text(word("taskBar.pin")), Some(crate::i18n::tr_id(de, "window.taskBar.pin", command_title("window.taskBar.pin"))));
    assert_eq!(rows.text(word("taskBar.move")), None, "no German row for Move Bar");
    assert_eq!(rows.text(word("taskBar.reset")), None, "no such command");
    let english = canvas::task_bar::bar_words(crate::i18n::Lang::EN, "Move Bar", "Hide Bar", "window.taskBar.pin", "window.taskBar.reset");
    assert_eq!(english.text(word("taskBar.move")), Some("Move Bar"));
    assert_eq!(english.text(word("taskBar.reset")), Some(command_title("window.taskBar.reset")));
}

/// Every action and chip the bar offers, for every kind of selection and tool, has an id in Bar
/// Actions, and with all of them turned off the bar shows none of them but still shows, with More
/// options. That covers Connect and Join (both `join`), the actions matched by the tool they switch to
/// (`editPath`, `drawPencil`, `smoothToolOptions`), the Smooth tool's Fidelity, Dynamic Text, an Image
/// Trace object's Expand, the Type tool's Fill with type selected and while it edits type, and the
/// Artboard tool's actions.
#[test]
fn every_action_the_bar_offers_can_be_turned_off() {
    let dir = crate::tests_folder::Folder::new("ui-taskbar-actions");
    type Setup<'a> = Box<dyn Fn(&mut VectorcraftApp) + 'a>;
    let cases: Vec<(&str, Setup, &[&str])> = vec![
        (
            "an open path",
            Box::new(|app| {
                let l = open_line(app);
                select(app, &[l]);
            }),
            &["join", "editPath", "offsetPath", "simplify", "duplicate"],
        ),
        (
            "a path the Direct Selection tool selects whole",
            Box::new(|app| {
                let l = open_line(app);
                select(app, &[l]);
                app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
            }),
            &["join", "convertToCorner", "convertToSmooth", "simplify", "smooth", "duplicate"],
        ),
        (
            "anchors picked out",
            Box::new(|app| {
                let l = open_line(app);
                app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
                app.run("select.anchors", json!({"id": l, "anchors": [[0, 1]]})).unwrap();
            }),
            &["removeAnchorPoints", "join", "cutPath", "convertToCorner", "convertToSmooth"],
        ),
        (
            "two paths",
            Box::new(|app| {
                let ids = two_shapes(app);
                select(app, &ids);
            }),
            &["group", "unite", "duplicate"],
        ),
        (
            "a group",
            Box::new(|app| {
                let ids = two_shapes(app);
                select(app, &ids);
                app.run("object.group", json!({})).unwrap();
            }),
            &["ungroup", "isolate", "duplicate"],
        ),
        (
            "a compound path",
            Box::new(|app| {
                compound(app);
            }),
            &["editPath", "releaseCompoundPath", "duplicate"],
        ),
        (
            "a clipping group",
            Box::new(|app| {
                clipping_group(app);
            }),
            &["editClippingPath", "releaseClippingMask", "duplicate"],
        ),
        (
            "point type",
            Box::new(|app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello"})).unwrap());
                select(app, &[t]);
            }),
            &["createOutlines", "convertToAreaType", "dynamicText", "fill", "stroke", "lock"],
        ),
        (
            "the Type tool with type selected",
            Box::new(|app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello"})).unwrap());
                select(app, &[t]);
                app.run("tool.select", json!({"tool": "type"})).unwrap();
            }),
            &["fill"],
        ),
        (
            "the Type tool editing type",
            Box::new(|app| {
                edited_type(app, "type");
            }),
            &["fill"],
        ),
        (
            "area type",
            Box::new(|app| {
                let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello"})).unwrap());
                select(app, &[t]);
                app.run("type.convertToAreaType", json!({})).unwrap();
                select(app, &[t]);
            }),
            &["createOutlines", "convertToPointType", "dynamicText"],
        ),
        (
            "type on a closed path",
            Box::new(|app| {
                let t = path_type(app, true);
                select(app, &[t]);
            }),
            &["createOutlines", "typeOnPathOptions", "centerOnTop", "centerOnBottom", "dynamicText"],
        ),
        (
            "an Image Trace object",
            Box::new(|app| {
                place_image(app, &dir);
                app.run("imageTrace.make", json!({"params": {}})).unwrap();
            }),
            &["expand", "duplicate"],
        ),
        (
            "an image",
            Box::new(|app| {
                place_image(app, &dir);
            }),
            &["imageTrace", "cropImage", "removeBackground", "duplicate"],
        ),
        (
            "an image with a path",
            Box::new(|app| {
                let img = place_image(app, &dir);
                let r = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap());
                select(app, &[img, r]);
            }),
            &["group", "makeClippingMask", "duplicate"],
        ),
        ("a blank canvas", Box::new(|_| {}), &["drawPencil", "placeImage"]),
        (
            "a shape tool after drawing",
            Box::new(|app| {
                drag_with(app, "rectangle", (60.0, 60.0), (120.0, 120.0));
            }),
            &["editPath"],
        ),
        (
            "the Smooth tool",
            Box::new(|app| {
                let e = id(app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 120, "height": 80})).unwrap());
                select(app, &[e]);
                app.run("tool.select", json!({"tool": "smooth"})).unwrap();
            }),
            &["fidelity", "smoothToolOptions"],
        ),
        (
            "the Free Transform tool",
            Box::new(|app| {
                two_shapes(app);
                app.run("tool.select", json!({"tool": "freeTransform"})).unwrap();
            }),
            &["constrain", "transformMode"],
        ),
        (
            "the Dimension tool",
            Box::new(|app| {
                two_shapes(app);
                app.run("tool.select", json!({"tool": "dimension"})).unwrap();
            }),
            &["dimensionType", "dimensionToolOptions"],
        ),
        (
            "the Objects on Path tool",
            Box::new(|app| {
                let (_, members) = objects_on_path(app);
                app.run("object.objectsOnPath.selectMember", json!({"member": members[0]})).unwrap();
                app.run("tool.select", json!({"tool": "objectsOnPath"})).unwrap();
            }),
            &["objectsOnPathToolOptions", "detachFromPath", "expandObjectsOnPath"],
        ),
        (
            "the Artboard tool",
            Box::new(|app| {
                app.run("artboard.new", json!({"x": 420, "y": 0, "width": 200, "height": 200})).unwrap();
                app.run("tool.select", json!({"tool": "artboard"})).unwrap();
            }),
            &["resizeArtboard", "duplicateArtboards", "rearrangeArtboards", "exportArtboards"],
        ),
    ];
    for (case, setup, expected) in cases {
        let mut app = app();
        app.run("tool.select", json!({"tool": "selection"})).unwrap();
        setup(&mut app);
        let o = offer(&mut app).unwrap_or_else(|| panic!("{case}: the bar shows"));
        assert!(!o.listed.is_empty(), "{case}: the bar lists actions");
        for (label, action, _) in &o.listed {
            assert!(action.is_some(), "{case}: {label} has no id in Bar Actions");
        }
        let ids: Vec<&str> = o.listed.iter().filter_map(|l| l.1).collect();
        for action in expected {
            assert!(ids.contains(action), "{case}: {action} in {ids:?}");
        }
        for action in &ids {
            show_action(&mut app, action, false);
        }
        let off = offer(&mut app).unwrap_or_else(|| panic!("{case}: the bar still shows"));
        assert!(off.actions.is_empty() && off.chips.is_empty(), "{case}: every action is off: {:?}", names_of(&off));
        assert_eq!(off.listed.len(), o.listed.len(), "{case}: Bar Actions still lists them");
        // The bar still shows, with More Options, where Bar Actions turns them back on.
        let more = on_canvas(&mut app, |rig| rig.target(BAR).is_some() && rig.target("More Options").is_some());
        assert!(more, "{case}: the bar still shows its More Options");
    }
}
