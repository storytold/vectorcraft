//! What the Pathfinder panel's operations take from the selection: the inline graphics of type, the
//! raised members of an expanded Intertwine, and how many shapes the panel counts.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Effect, InlineArt, Knockout, Node, NodeKind, Symbol, TextKind, TextObject, TextRun};
use vectorcraft_engine::cmd::{OperandTaker, operand_count};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

fn blue() -> Paint {
    Paint::solid(Color::rgb(0.0, 0.0, 1.0))
}

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("test", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn made(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
}

/// A rectangle filled with `fill` and without a stroke.
fn rect(s: &mut Session, r: Rect, fill: Paint) -> NodeId {
    let id = made(&s.execute("shape.rectangle", &json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()})).unwrap());
    edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0).into());
    id
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    made(&s.execute("object.group", &json!({})).unwrap())
}

/// A Transform effect on `id` with `params`.
fn transform(s: &mut Session, id: NodeId, params: Value) {
    edit(s, id, |n| n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true }));
}

/// The paths that `op` makes of the selection.
fn pieces(s: &mut Session, op: &str) -> Vec<Node> {
    let r = s.execute(&format!("object.pathfinder.{op}"), &json!({})).unwrap();
    reply_pieces(s, &r)
}

fn reply_pieces(s: &Session, r: &Value) -> Vec<Node> {
    let mut out = vec![];
    s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
        // The members of a compound path are drawn as that path.
        if matches!(n.kind, NodeKind::Compound { .. }) || matches!(n.kind, NodeKind::Path { .. }) && !n.appearance.items.is_empty() {
            out.push(n.clone());
        }
    });
    out
}

/// The area of the `pieces` with fill `paint`.
fn area(pieces: &[Node], paint: &Paint) -> f64 {
    let shapes = pieces.iter().filter(|n| n.appearance.fill_paint() == *paint);
    shapes.filter_map(vectorcraft_flatten::outline::node_path).map(|(path, rule)| craft_pathops::area(&path, rule).abs()).sum()
}

#[track_caller]
fn assert_area(got: f64, want: f64) {
    assert!((got - want).abs() < 1.0, "{got}, want {want}");
}

/// The type "H" in blue, 40 pt, with a symbol of a red square after it when `graphic`. The square is as
/// high as the type size, so its area is 1600 pt².
fn type_with_square(s: &mut Session, graphic: bool) -> NodeId {
    let square = rect(s, Rect::new(500.0, 500.0, 540.0, 540.0), red());
    s.execute("symbol.new", &json!({"ids": [square.0], "name": "Square"})).unwrap();
    let id = made(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "H", "size": 40})).unwrap());
    edit(s, id, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.fill = blue();
    });
    if graphic {
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Square"})).unwrap();
    }
    id
}

/// The area of the letter of [`type_with_square`].
fn letter_area() -> f64 {
    let mut s = session();
    let id = type_with_square(&mut s, false);
    select(&mut s, &[id]);
    let letter = area(&pieces(&mut s, "unite"), &blue());
    assert!(letter > 50.0, "{letter}");
    letter
}

/// In a Shape Mode, type and its inline graphics are one shape in the style of the type, alone and in a
/// group that a Transform effect makes twice as wide.
#[test]
fn a_shape_mode_takes_type_with_its_inline_graphics_as_one_shape() {
    let whole = letter_area() + 1_600.0;
    let mut s = session();
    let text = type_with_square(&mut s, true);
    select(&mut s, &[text]);
    for (taker, want) in [(OperandTaker::ShapeMode, 1), (OperandTaker::Trap, 1), (OperandTaker::Pathfinder, 2)] {
        assert_eq!(operand_count(&s.doc().unwrap().doc, &[text], taker), want, "{taker:?}");
    }
    let made = pieces(&mut s, "unite");
    assert_eq!(made.len(), 1);
    assert_area(area(&made, &blue()), whole);

    let mut s = session();
    let back = rect(&mut s, Rect::new(0.0, 0.0, 400.0, 200.0), red());
    let text = type_with_square(&mut s, true);
    let g = group(&mut s, &[back, text]);
    transform(&mut s, g, json!({"scaleH": 200.0, "reference": 0}));
    select(&mut s, &[g]);
    assert_area(area(&pieces(&mut s, "intersect"), &blue()), 2.0 * whole);
}

/// Divide takes the art of an inline graphic as shapes of their own in front of the letters, with the
/// opacity of the type, alone and in a group that a Transform effect makes twice as wide.
#[test]
fn divide_takes_the_art_of_inline_graphics_as_shapes() {
    let letter = letter_area();
    for scale in [1.0, 2.0] {
        let mut s = session();
        let text = type_with_square(&mut s, true);
        edit(&mut s, text, |n| n.opacity = 0.5);
        let mut selected = text;
        if scale > 1.0 {
            selected = group(&mut s, &[text]);
            transform(&mut s, selected, json!({"scaleH": 100.0 * scale, "reference": 0}));
        }
        select(&mut s, &[selected]);
        let made = pieces(&mut s, "divide");
        assert_area(area(&made, &red()), scale * 1_600.0);
        assert_area(area(&made, &blue()), scale * letter);
        assert_eq!(made.iter().map(|n| n.opacity).collect::<Vec<_>>(), [0.5; 2], "at {scale}");
    }
}

/// Divide takes the inline square at the position and size drawn by the type's effect and the group's move.
#[test]
fn divide_takes_inline_art_with_the_type_and_group_transforms() {
    let mut s = session();
    let text = type_with_square(&mut s, true);
    transform(&mut s, text, json!({"scaleH": 200.0, "reference": 4}));
    let g = group(&mut s, &[text]);
    transform(&mut s, g, json!({"moveH": 30.0}));
    let doc = &s.doc().unwrap().doc;
    let art = vectorcraft_render::effects::reshape(Some(doc), doc.node(text).unwrap(), None).unwrap();
    let mut inline = None;
    art.walk(&mut |n| {
        if n.extras().inline_art {
            inline = n.geometric_bounds();
        }
    });
    let b = inline.expect("the reshaped inline square");
    select(&mut s, &[g]);
    let made = pieces(&mut s, "divide");
    let mut red_pieces = made.iter().filter(|n| n.appearance.fill_paint() == red());
    let got = red_pieces.next().expect("the red square").geometric_bounds().unwrap();
    assert!(red_pieces.next().is_none());
    let want = [b.x0 + 30.0, b.y0, b.x1 + 30.0, b.y1];
    for (got, want) in [got.x0, got.y0, got.x1, got.y1].into_iter().zip(want) {
        assert!((got - want).abs() < 0.01, "{got}, want {want}");
    }
}

/// Crop removes the letter, which still takes part in Intersect as an operand without area.
/// Type with only the inline square, or with a space beside it, contributes just the square.
#[test]
fn intersect_keeps_an_empty_letter_operand_beside_inline_art() {
    for reshape in [false, true] {
        for letters in ["", " ", "H"] {
            let mut s = session();
            let back = rect(&mut s, Rect::new(0.0, 0.0, 400.0, 200.0), blue());
            let text = type_with_square(&mut s, true);
            edit(&mut s, text, |n| {
                let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
                if letters.is_empty() {
                    t.runs.retain(|r| r.inline.is_some());
                } else {
                    t.runs[0].text = letters.into();
                }
                n.appearance.effects.push(Effect { id: "pathfinder.crop".into(), params: json!({}), visible: true });
            });
            let g = group(&mut s, &[back, text]);
            if reshape {
                transform(&mut s, g, json!({"scaleH": 200.0, "reference": 0}));
            }
            select(&mut s, &[g]);
            if letters == "H" {
                let error = s.execute("object.pathfinder.intersect", &json!({})).unwrap_err().to_string();
                assert!(error.contains("empty result"), "reshaped: {reshape}, {error}");
            } else {
                let made = pieces(&mut s, "intersect");
                assert_area(area(&made, &red()), if reshape { 3_200.0 } else { 1_600.0 });
            }
        }
    }
}

/// A live Pathfinder effect takes type with its inline graphics: Add as one shape in the style of the type,
/// Divide as the letters and the red square. The same goes for type with a Pathfinder or a Transform effect
/// of its own, and for type in a group with a Transform effect.
#[test]
fn a_live_effect_takes_type_with_its_inline_graphics() {
    let letter = letter_area();
    for (own, grouped) in [(None, false), (Some("pathfinder.add"), false), (Some("distort.transform"), false), (Some("distort.transform"), true)] {
        for (op, blue_area, red_area) in [("pathfinder.add", letter + 1_600.0 + 400.0, 0.0), ("pathfinder.divide", letter, 1_600.0 + 400.0)] {
            let mut s = session();
            let back = rect(&mut s, Rect::new(300.0, 300.0, 320.0, 320.0), red());
            let text = type_with_square(&mut s, true);
            let front = if grouped { group(&mut s, &[text]) } else { text };
            if let Some(own) = own {
                let params = if own == "distort.transform" { json!({"moveH": 30.0}) } else { json!({}) };
                edit(&mut s, front, |n| n.appearance.effects.push(Effect { id: own.into(), params, visible: true }));
            }
            let g = group(&mut s, &[back, front]);
            edit(&mut s, g, |n| n.appearance.effects.push(Effect { id: op.into(), params: json!({}), visible: true }));
            let doc = &s.doc().unwrap().doc;
            let hook = |n: &Node| vectorcraft_render::effects::outline_object(Some(doc), n);
            let drawn = vectorcraft_render::effects::pathfinder_children(Some(doc), doc.node(g).unwrap(), Some(&hook)).unwrap();
            let drawn: Vec<Node> = drawn.iter().map(|n| Node::clone(n)).collect();
            let got = [area(&drawn, &blue()), area(&drawn, &red())];
            let near = (got[0] - blue_area).abs() < 1.0 && (got[1] - red_area).abs() < 1.0;
            assert!(near, "{op} around type with {own:?}, in a group: {grouped}: {got:?}, want {blue_area} and {red_area}");
        }
    }
}

/// The area of a compound shape has the inline graphics of the type in it.
#[test]
fn a_compound_shape_takes_type_with_its_inline_graphics() {
    let mut s = session();
    let back = rect(&mut s, Rect::new(300.0, 300.0, 320.0, 320.0), red());
    let text = type_with_square(&mut s, true);
    select(&mut s, &[back, text]);
    let shape = made(&s.execute("object.compoundShape.make", &json!({})).unwrap());
    let doc = &s.doc().unwrap().doc;
    let hook = |n: &Node| vectorcraft_render::effects::outline_object(Some(doc), n);
    let area = vectorcraft_render::effects::compound_shape_area(Some(doc), doc.node(shape).unwrap(), Some(&hook)).unwrap();
    assert_area(craft_pathops::area(&area, craft_geom::FillRule::NonZero).abs(), letter_area() + 1_600.0 + 400.0);
}

/// In a group with a Pathfinder effect type counts as its letters and each of its inline graphics, for Trap
/// too, as the effect takes them.
#[test]
fn inline_graphics_in_a_group_with_a_pathfinder_effect_are_counted() {
    for (graphic, want) in [(false, 1), (true, 2)] {
        let mut s = session();
        let text = type_with_square(&mut s, graphic);
        let g = group(&mut s, &[text]);
        edit(&mut s, g, |n| n.appearance.effects.push(Effect { id: "pathfinder.divide".into(), params: json!({}), visible: true }));
        for taker in [OperandTaker::ShapeMode, OperandTaker::Pathfinder, OperandTaker::Trap] {
            assert_eq!(operand_count(&s.doc().unwrap().doc, &[g], taker), want, "{taker:?}, graphic: {graphic}");
        }
    }
}

/// White space counts beside an inline graphic when it has an underline, a strikethrough, a tab leader or a list
/// marker, as the effect takes what it draws. So do the list marker and the ruby reading of the graphic itself. A line
/// separator has no width and no bar.
#[test]
fn white_space_that_draws_beside_an_inline_graphic_is_counted() {
    use vectorcraft_doc::text::ParaList;
    use vectorcraft_doc::{RubySpan, TabAlign, TabStop};

    fn graphic_alone(t: &mut TextObject) {
        t.runs.remove(0);
        t.runs[0].style.fill = blue();
    }
    fn lead(t: &mut TextObject, leader: &str) {
        t.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: leader.into(), align_on: '.' }];
    }
    fn underline_and_strike(t: &mut TextObject) {
        t.runs[0].style.underline = true;
        t.runs[0].style.strikethrough = true;
    }
    type Case = (&'static str, &'static str, fn(&mut TextObject), usize);
    let cases: [Case; _] = [
        ("plain spaces", "   ", |_| {}, 1),
        ("underlined spaces", "   ", |t| t.runs[0].style.underline = true, 2),
        ("struck spaces", "   ", |t| t.runs[0].style.strikethrough = true, 2),
        ("a line separator with both bars", "\u{2028}", underline_and_strike, 1),
        ("a tab without a leader", "\t", |t| lead(t, ""), 1),
        ("a tab with a leader", "\t", |t| lead(t, "."), 2),
        ("a space in a list", " ", |t| t.para.list = Some(ParaList::default()), 2),
        ("the graphic alone", "", graphic_alone, 1),
        (
            "the graphic alone in a list",
            "",
            |t| {
                graphic_alone(t);
                t.para.list = Some(ParaList::default());
            },
            2,
        ),
        (
            "the graphic alone with a ruby reading",
            "",
            |t| {
                graphic_alone(t);
                t.ruby = vec![RubySpan::new(0, t.runs[0].text.len(), "Hi")];
            },
            2,
        ),
    ];
    for (what, characters, change, want) in cases {
        let mut s = session();
        let text = type_with_square(&mut s, true);
        edit(&mut s, text, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.runs[0].text = characters.into();
            change(t);
        });
        let g = group(&mut s, &[text]);
        edit(&mut s, g, |n| n.appearance.effects.push(Effect { id: "pathfinder.divide".into(), params: json!({}), visible: true }));
        let doc = &s.doc().unwrap().doc;
        for taker in [OperandTaker::ShapeMode, OperandTaker::Pathfinder, OperandTaker::Trap] {
            assert_eq!(operand_count(doc, &[g], taker), want, "{taker:?}, {what}");
        }
        let hook = |n: &Node| vectorcraft_render::effects::outline_object(Some(doc), n);
        let drawn = vectorcraft_render::effects::pathfinder_children(Some(doc), doc.node(g).unwrap(), Some(&hook)).unwrap();
        let drawn: Vec<Node> = drawn.iter().map(|n| Node::clone(n)).collect();
        assert_eq!(area(&drawn, &blue()) > 1.0, want == 2, "{what}: what the effect takes");
    }
}

/// Vertical type, type on a path and type that its area has no room for draw no underline or strikethrough, so
/// an underlined space in them counts for nothing beside an inline graphic. A letter counts.
#[test]
fn an_underlined_space_counts_only_in_type_that_draws_the_bar() {
    let on_path = || TextKind::OnPath { path: shapes::line(Point::new(20.0, 100.0), Point::new(300.0, 100.0)), start: 0.0, end: None };
    let area = |height: f64| TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 60.0, 320.0, 60.0 + height)) };
    for (vertical, kind, letters, want) in [
        (false, None, "   ", 2),
        (false, Some(area(200.0)), "   ", 2),
        (false, Some(area(2.0)), "   ", 1),
        (true, None, "   ", 1),
        (false, Some(on_path()), "   ", 1),
        (true, None, " H ", 2),
        (false, Some(on_path()), " H ", 2),
    ] {
        let mut s = session();
        let text = type_with_square(&mut s, true);
        let what = format!("vertical: {vertical}, on a path: {}, {letters:?}", kind.is_some());
        edit(&mut s, text, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.vertical = vertical;
            if let Some(kind) = kind {
                t.kind = kind;
            }
            t.runs[0].text = letters.into();
            t.runs[0].style.underline = true;
            t.runs[0].style.strikethrough = true;
        });
        // Alone, the letters and the symbol of the graphic count for a Pathfinder.
        assert_eq!(operand_count(&s.doc().unwrap().doc, &[text], OperandTaker::Pathfinder), want, "alone, {what}");
        let g = group(&mut s, &[text]);
        edit(&mut s, g, |n| n.appearance.effects.push(Effect { id: "pathfinder.divide".into(), params: json!({}), visible: true }));
        for taker in [OperandTaker::ShapeMode, OperandTaker::Pathfinder, OperandTaker::Trap] {
            assert_eq!(operand_count(&s.doc().unwrap().doc, &[g], taker), want, "{taker:?}, {what}");
        }
    }
}

/// Hidden type in a group that a Transform effect reshapes adds neither its letters nor its graphics.
#[test]
fn the_inline_graphics_of_hidden_type_take_no_part() {
    let mut s = session();
    let back = rect(&mut s, Rect::new(0.0, 0.0, 400.0, 200.0), blue());
    let text = type_with_square(&mut s, true);
    let g = group(&mut s, &[back, text]);
    transform(&mut s, g, json!({"scaleH": 200.0, "reference": 0}));
    edit(&mut s, text, |n| n.visible = false);
    select(&mut s, &[g]);
    let made = pieces(&mut s, "divide");
    assert_eq!(made.len(), 1);
    assert_area(area(&made, &blue()), 160_000.0);
}

/// The shapes of an inline graphic have the opacity of the groups they are in, inside that of the type.
#[test]
fn the_shapes_of_an_inline_graphic_keep_the_opacity_of_its_groups() {
    let mut s = session();
    let text = type_with_square(&mut s, true);
    s.edit("test", |d, _| {
        let square = d.symbols[0].art.clone();
        let mut around = Node::group(d.alloc_id(), vec![square]);
        around.opacity = 0.5;
        d.symbols[0].art = Arc::new(around);
        d.node_mut(text).unwrap().opacity = 0.5;
        Ok(())
    })
    .unwrap();
    select(&mut s, &[text]);
    let made = pieces(&mut s, "divide");
    let of = |paint: Paint| made.iter().filter(|n| n.appearance.fill_paint() == paint).map(|n| n.opacity).collect::<Vec<_>>();
    assert_eq!((of(red()), of(blue())), (vec![0.25], vec![0.5]));
}

/// Inline placement shows the symbol root even if hidden, and respects the visibility of its children.
#[test]
fn inline_graphics_count_a_hidden_symbol_root_but_skip_hidden_children() {
    let mut s = session();
    let text = type_with_square(&mut s, true);
    let count = |s: &Session| operand_count(&s.doc().unwrap().doc, &[text], OperandTaker::Pathfinder);
    s.edit("test", |d, _| {
        Arc::make_mut(&mut d.symbols[0].art).visible = false;
        Ok(())
    })
    .unwrap();
    assert_eq!(count(&s), 2, "the letter and the inline square");
    s.edit("test", |d, _| {
        let square = d.symbols[0].art.clone();
        let mut root = Node::group(d.alloc_id(), vec![square]);
        root.visible = false;
        d.symbols[0].art = Arc::new(root);
        Ok(())
    })
    .unwrap();
    assert_eq!(count(&s), 1, "only the letter");
}

/// A red and a blue square of 40 pt that overlap by half, expanded from an Intertwine in a group with a Trap
/// effect. The red one, at the back, is raised over the blue one in the upper half of the overlap.
fn expanded_intertwine(s: &mut Session) -> NodeId {
    let squares = [(50.0, red()), (70.0, blue())].map(|(x, fill)| rect(s, Rect::new(x, 50.0, x + 40.0, 90.0), fill));
    select(s, &squares);
    let woven = made(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let g = group(s, &[woven]);
    let area = shapes::rectangle(Rect::new(70.0, 30.0, 90.0, 70.0));
    edit(s, squares[0], |n| n.extras_mut().intertwine = Some(Box::new(area)));
    s.execute("effect.apply", &json!({"effect": "pathfinder.trap", "params": {}, "ids": [g.0]})).unwrap();
    select(s, &[woven]);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let mut marked = 0;
    s.doc().unwrap().doc.node(g).unwrap().walk(&mut |n| marked += usize::from(n.extras().raised_copy));
    assert_eq!(marked, 1, "the copy of the raised square");
    g
}

/// The operations that depend on which shape is in front keep a raised member in front where the canvas
/// shows it, also in a group that a Transform effect makes twice as wide.
#[test]
fn a_raised_member_stays_in_front_where_it_is_raised() {
    for op in ["divide", "trim", "merge", "crop"] {
        for scale in [1.0, 2.0] {
            let mut s = session();
            let g = expanded_intertwine(&mut s);
            if scale > 1.0 {
                transform(&mut s, g, json!({"scaleH": 100.0 * scale, "reference": 0}));
            }
            let mut selected = vec![g];
            if op == "crop" {
                // The shape in front crops the others and gives no piece.
                selected.push(rect(&mut s, Rect::new(0.0, 0.0, 400.0, 200.0), Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
            }
            select(&mut s, &selected);
            let made = pieces(&mut s, op);
            let (back, front) = (area(&made, &red()), area(&made, &blue()));
            assert!((back - scale * 1_200.0).abs() < 1.0 && (front - scale * 1_200.0).abs() < 1.0, "{op} at {scale}: {back} and {front}");
        }
    }
}

/// Divide keeps the raised area when an open path cuts the squares below it.
#[test]
fn divide_with_an_open_path_keeps_the_raised_area_without_warning() {
    let mut s = session();
    let g = expanded_intertwine(&mut s);
    let line = made(&s.execute("shape.line", &json!({"x1": 40, "y1": 80, "x2": 120, "y2": 80})).unwrap());
    select(&mut s, &[g, line]);
    let reply = s.execute("object.pathfinder.divide", &json!({})).unwrap();
    assert!(reply.get("warning").is_none(), "{reply}");
    let pieces = reply_pieces(&s, &reply);
    assert_area(area(&pieces, &red()), 1_200.0);
    assert_area(area(&pieces, &blue()), 1_200.0);
}

/// Divide with an open path gives no warning when a clipping path hides the raised area, as the stacking
/// order is right then.
#[test]
fn divide_with_an_open_path_does_not_warn_about_a_clipped_raised_area() {
    let mut s = session();
    let g = expanded_intertwine(&mut s);
    let mask = rect(&mut s, Rect::new(40.0, 72.0, 120.0, 200.0), Paint::None);
    let clipped = made(&s.execute("object.clippingMask.make", &json!({"ids": [g.0, mask.0]})).unwrap());
    let line = made(&s.execute("shape.line", &json!({"x1": 40, "y1": 80, "x2": 120, "y2": 80})).unwrap());
    select(&mut s, &[clipped, line]);
    let reply = s.execute("object.pathfinder.divide", &json!({})).unwrap();
    assert!(reply.get("warning").is_none(), "{reply}");
    let pieces = reply_pieces(&s, &reply);
    assert_area(area(&pieces, &red()), 360.0);
    assert_area(area(&pieces, &blue()), 720.0);
}

/// `op` on the selection stops with the error of a limit and records no undo step.
#[track_caller]
fn assert_past_a_limit(s: &mut Session, op: &str) {
    let undo = s.doc().unwrap().history.undo.len();
    let error = s.execute(&format!("object.pathfinder.{op}"), &json!({})).unwrap_err().to_string();
    assert!(error.ends_with("select fewer objects"), "{op}: {error}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{op}");
}

/// A raised area with too many segments, or with too many that cross for one planar map, stops the
/// operation.
#[test]
fn a_raised_area_past_a_limit_stops_the_operation() {
    /// Give the marked copies in `n` the raised area `area`.
    fn raise_in(n: &mut Node, area: &PathData) {
        let copied = n.extras().raised_copy.then(|| n.clipping_path_index().unwrap());
        for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
            let c = Arc::make_mut(c);
            if copied == Some(i) {
                *c.path_data_mut().unwrap() = area.clone();
            } else {
                raise_in(c, area);
            }
        }
    }
    // Points on a circle, each `turn` after the one before: a polygon, or a star of lines through the middle.
    for (points, turn) in [(70_000, std::f64::consts::TAU / 70_000.0), (4_001, std::f64::consts::PI * 4_000.0 / 4_001.0)] {
        let at = |i: i32| {
            let (y, x) = (f64::from(i) * turn).sin_cos();
            (80.0 + 30.0 * x, 60.0 + 30.0 * y)
        };
        let mut outline = kurbo::BezPath::new();
        outline.move_to(at(0));
        (1..points).for_each(|i| outline.line_to(at(i)));
        outline.close_path();
        let mut s = session();
        let g = expanded_intertwine(&mut s);
        edit(&mut s, g, |n| raise_in(n, &PathData::from_bezpath(&outline)));
        select(&mut s, &[g]);
        assert_past_a_limit(&mut s, "trim");
    }
}

/// Type with inline graphics nested deeper than the canvas draws them stops the operation, alone, in a group
/// that a Transform effect reshapes, in a compound shape and in a group with a Pathfinder effect.
#[test]
fn inline_graphics_past_the_depth_limit_stop_the_operation() {
    let mut s = session();
    let text = type_with_square(&mut s, false);
    let deepest = format!("Level {}", vectorcraft_doc::MAX_INLINE_DEPTH);
    s.edit("test", |d, _| {
        let mut inner = "Square".to_string();
        for level in 1..=vectorcraft_doc::MAX_INLINE_DEPTH {
            let style = CharStyle { size: 40.0, ..Default::default() };
            let mut t = TextObject::point(craft_geom::Point::ORIGIN, "I", style.clone());
            t.runs.push(TextRun::inline(InlineArt::new(inner.as_str()), style));
            let art = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
            inner = format!("Level {level}");
            d.symbols.push(Symbol { dynamic: false, name: inner.clone(), art });
        }
        Ok(())
    })
    .unwrap();
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": deepest})).unwrap();
    let refused = |s: &mut Session, selected| {
        select(s, &[selected]);
        for op in ["unite", "divide"] {
            assert_past_a_limit(s, op);
        }
    };
    refused(&mut s, text);
    let around = group(&mut s, &[text]);
    edit(&mut s, around, |n| n.extras_mut().compound_shape = true);
    refused(&mut s, around);
    edit(&mut s, around, |n| {
        n.extras_mut().compound_shape = false;
        n.appearance.effects.push(Effect { id: "pathfinder.divide".into(), params: json!({}), visible: true });
    });
    refused(&mut s, around);
    edit(&mut s, around, |n| n.appearance.effects.clear());
    transform(&mut s, around, json!({"scaleH": 200.0, "reference": 0}));
    refused(&mut s, around);
}

/// Symbols that hold more art than the effects of a group take stop the operation, in the group itself and in
/// a group with effects inside it. Without effects on the groups, the instance takes no part.
#[test]
fn symbols_past_the_limit_of_a_groups_effects_stop_the_operation() {
    let mut s = session();
    let square = rect(&mut s, Rect::new(0.0, 0.0, 10.0, 10.0), red());
    let instance = made(&s.execute("symbol.new", &json!({"ids": [square.0], "name": "Level 0"})).unwrap());
    // Each symbol holds two instances of the one before: 2¹⁸ squares in the last, each in a group.
    s.edit("test", |d, _| {
        for level in 1..=18 {
            let two = [0, 1].map(|_| {
                let symbol = format!("Level {}", level - 1);
                Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Default::default() }))
            });
            let art = Arc::new(Node::group(d.alloc_id(), two.to_vec()));
            d.symbols.push(Symbol { dynamic: false, name: format!("Level {level}"), art });
        }
        Ok(())
    })
    .unwrap();
    let inner = group(&mut s, &[instance]);
    let beside = [20.0, 25.0].map(|x| rect(&mut s, Rect::new(x, 0.0, x + 10.0, 10.0), blue()));
    let outer = group(&mut s, &[inner, beside[0], beside[1]]);
    edit(&mut s, instance, |n| n.kind = NodeKind::SymbolInstance { symbol: "Level 18".into(), xf: Default::default() });
    select(&mut s, &[outer]);
    assert_area(area(&pieces(&mut s, "unite"), &blue()), 150.0);
    s.execute("edit.undo", &json!({})).unwrap();
    for with_effect in [inner, outer] {
        transform(&mut s, with_effect, json!({"moveH": 5.0}));
        select(&mut s, &[outer]);
        assert_past_a_limit(&mut s, "unite");
    }
}

/// A hidden effect on a fill in the art of a symbol stays hidden whatever its parameters are named.
#[test]
fn a_hidden_fill_effect_of_a_symbol_stays_hidden_on_the_pieces() {
    let mut s = session();
    let square = rect(&mut s, Rect::new(0.0, 0.0, 40.0, 40.0), red());
    edit(&mut s, square, |n| {
        let params = json!({"offset": 5.0, "_aside": true});
        n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params, visible: false });
    });
    let instance = made(&s.execute("symbol.new", &json!({"ids": [square.0], "name": "Hidden"})).unwrap());
    let over = rect(&mut s, Rect::new(30.0, 0.0, 70.0, 40.0), blue());
    let g = group(&mut s, &[instance, over]);
    transform(&mut s, g, json!({"moveH": 5.0}));
    select(&mut s, &[g]);
    let pieces = pieces(&mut s, "divide");
    assert_area(area(&pieces, &red()), 1_200.0);
    let shown: Vec<bool> = pieces.iter().flat_map(|n| &n.appearance.items).flat_map(|i| i.effects().iter().map(|e| e.visible)).collect();
    assert_eq!(shown, [false]);
}

/// Of several selected objects the panel counts those that an operation takes.
#[test]
fn hidden_objects_of_a_selection_are_not_counted() {
    let mut s = session();
    let [a, b, c] = [0.0, 50.0, 100.0].map(|x| rect(&mut s, Rect::new(x, 0.0, x + 40.0, 40.0), red()));
    let g = group(&mut s, &[c]);
    let count = |s: &Session, ids: &[NodeId]| operand_count(&s.doc().unwrap().doc, ids, OperandTaker::ShapeMode);
    assert_eq!(count(&s, &[]), 0);
    assert_eq!(count(&s, &[a, b]), 2);
    assert_eq!(count(&s, &[a, g]), 2);
    for id in [b, c] {
        edit(&mut s, id, |n| n.visible = false);
    }
    assert_eq!(count(&s, &[a, b]), 1, "a hidden object");
    assert_eq!(count(&s, &[a, g]), 1, "a group of hidden art");
    assert_eq!(count(&s, &[b]), 0, "a hidden object alone");
    let shown = [200.0, 220.0, 240.0].map(|x| rect(&mut s, Rect::new(x, 0.0, x + 40.0, 40.0), blue()));
    let shown = group(&mut s, &shown);
    assert_eq!(count(&s, &[g, shown]), 3, "the shapes of the only group that shows");
}

/// The copies that a Transform of a group makes of its only path count when they are separate shapes, as
/// those of a path with a fill and a stroke are. The copies of a path with one fill are one shape with it.
#[test]
fn the_separate_copies_of_a_groups_only_path_are_counted() {
    for (stroke, copies, want) in [(Paint::None, 1, 1), (blue(), 1, 2), (blue(), 0, 1)] {
        let mut s = session();
        let one = rect(&mut s, Rect::new(0.0, 0.0, 100.0, 100.0), red());
        edit(&mut s, one, |n| n.appearance = Appearance::basic(red(), stroke, 2.0).into());
        let g = group(&mut s, &[one]);
        transform(&mut s, g, json!({"moveH": 50.0, "copies": copies}));
        let count = |taker| operand_count(&s.doc().unwrap().doc, &[g], taker);
        assert_eq!(count(OperandTaker::ShapeMode), want, "{copies} copies");
        assert_eq!(count(OperandTaker::Trap), 1, "{copies} copies: one object to trap");
        if want == 2 {
            select(&mut s, &[g]);
            assert_area(area(&pieces(&mut s, "minusFront"), &red()), 5_000.0);
        }
    }
}

#[test]
fn trap_counts_separate_copies_where_traps_stay_outside() {
    let mut s = session();
    let one = rect(&mut s, Rect::new(0.0, 0.0, 100.0, 100.0), red());
    edit(&mut s, one, |n| n.appearance = Appearance::basic(red(), blue(), 2.0).into());
    let g = group(&mut s, &[one]);
    transform(&mut s, g, json!({"moveH": 50.0, "copies": 1}));
    let count = |s: &Session, id| operand_count(&s.doc().unwrap().doc, &[id], OperandTaker::Trap);

    edit(&mut s, g, |n| n.knockout = Knockout::On);
    assert_eq!(count(&s, g), 2);
    edit(&mut s, g, |n| n.knockout = Knockout::Off);
    assert_eq!(count(&s, g), 1);

    let outer = group(&mut s, &[g]);
    edit(&mut s, outer, |n| n.knockout = Knockout::On);
    assert_eq!(count(&s, outer), 2);
    assert_eq!(count(&s, g), 2);
}

#[test]
fn trap_counts_ancestor_copies_for_a_directly_selected_path() {
    let mut s = session();
    let path = rect(&mut s, Rect::new(0.0, 0.0, 100.0, 100.0), red());
    edit(&mut s, path, |n| n.appearance = Appearance::basic(red(), blue(), 2.0).into());
    let moved = group(&mut s, &[path]);
    transform(&mut s, moved, json!({"moveH": 50.0, "copies": 1}));
    let outer = group(&mut s, &[moved]);
    let count = |s: &Session, taker| operand_count(&s.doc().unwrap().doc, &[path], taker);

    assert_eq!(count(&s, OperandTaker::Trap), 1);
    edit(&mut s, outer, |n| n.knockout = Knockout::On);
    assert_eq!(count(&s, OperandTaker::Trap), 2);
    assert_eq!(count(&s, OperandTaker::ShapeMode), 1);
}

/// In a group with a Transform a symbol instance counts as the shapes of its symbol, with the copies that are
/// separate shapes, and a live object that the Transform copies counts as two. Trap leaves both out,
/// whether its traps go inside the group or outside it.
#[test]
fn symbols_and_live_objects_in_a_transformed_group_are_counted() {
    let counts =
        |s: &Session, g: NodeId| [OperandTaker::ShapeMode, OperandTaker::Trap].map(|taker| operand_count(&s.doc().unwrap().doc, &[g], taker));
    for copies in [0, 1] {
        let mut s = session();
        let one = rect(&mut s, Rect::new(0.0, 0.0, 100.0, 100.0), red());
        edit(&mut s, one, |n| n.appearance = Appearance::basic(red(), blue(), 2.0).into());
        let instance = made(&s.execute("symbol.new", &json!({"ids": [one.0], "name": "One"})).unwrap());
        let g = group(&mut s, &[instance]);
        transform(&mut s, g, json!({"moveH": 50.0, "copies": copies}));
        assert_eq!(counts(&s, g), [1 + copies, 0], "an instance with {copies} copies");
        edit(&mut s, g, |n| n.knockout = Knockout::On);
        assert_eq!(counts(&s, g), [1 + copies, 0], "an instance in a knockout group");

        let ends = [200.0, 300.0].map(|x| rect(&mut s, Rect::new(x, 0.0, x + 20.0, 20.0), red()));
        select(&mut s, &ends);
        let blend = made(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap());
        let g = group(&mut s, &[blend]);
        transform(&mut s, g, json!({"moveV": 50.0, "copies": copies}));
        assert_eq!(counts(&s, g), [1 + copies, 0], "a blend with {copies} copies");
        edit(&mut s, g, |n| n.knockout = Knockout::On);
        assert_eq!(counts(&s, g), [1 + copies, 0], "a blend in a knockout group");
    }

    let mut s = session();
    let squares = [(0.0, red()), (50.0, blue())].map(|(x, fill)| rect(&mut s, Rect::new(x, 0.0, x + 100.0, 100.0), fill));
    let instance = made(&s.execute("symbol.new", &json!({"ids": squares.map(|id| id.0), "name": "Two"})).unwrap());
    let g = group(&mut s, &[instance]);
    transform(&mut s, g, json!({"scaleH": 200.0, "reference": 0}));
    assert_eq!(counts(&s, g), [2, 0], "a symbol of two squares");
    select(&mut s, &[g]);
    assert_area(area(&pieces(&mut s, "minusFront"), &red()), 10_000.0);
}

/// The area of a compound shape takes the art of the blends in it, so Trap counts them in a reshaped group
/// too, and traps that area with the square beside it.
#[test]
fn trap_counts_blends_in_a_compound_shape_of_a_transformed_group() {
    let mut s = session();
    let blends = [0.0, 100.0].map(|y| {
        let ends = [200.0, 300.0].map(|x| rect(&mut s, Rect::new(x, y, x + 20.0, y + 20.0), red()));
        select(&mut s, &ends);
        made(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap())
    });
    select(&mut s, &blends);
    let shape = made(&s.execute("object.compoundShape.make", &json!({})).unwrap());
    let square = rect(&mut s, Rect::new(310.0, 0.0, 360.0, 20.0), blue());
    let g = group(&mut s, &[shape, square]);
    transform(&mut s, g, json!({"moveV": 50.0}));
    edit(&mut s, g, |n| n.knockout = Knockout::On);
    assert_eq!(operand_count(&s.doc().unwrap().doc, &[g], OperandTaker::Trap), 3);
    select(&mut s, &[g]);
    let reply = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100})).unwrap();
    assert_eq!(reply["ids"].as_array().map(Vec::len), Some(1), "one group of traps above the group: {reply}");
}

/// Type that clips a group is no shape of it.
#[test]
fn type_that_clips_a_group_is_not_counted() {
    let mut s = session();
    let art = rect(&mut s, Rect::new(0.0, 0.0, 100.0, 100.0), red());
    let mask = made(&s.execute("text.create", &json!({"x": 10, "y": 80, "text": "H", "size": 60})).unwrap());
    let g = made(&s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap());
    let clip = s.doc().unwrap().doc.node(g).unwrap().clipping_path().unwrap().id;
    assert_eq!(clip, mask, "the type clips");
    assert_eq!(operand_count(&s.doc().unwrap().doc, &[g], OperandTaker::ShapeMode), 1);
}
