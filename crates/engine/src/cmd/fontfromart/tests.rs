use super::*;
use craft_geom::PathData;

/// A document of `width` by `height` points with one empty artboard.
fn session(width: f64, height: f64) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height})).unwrap();
    s
}

/// A document whose artboard, 600 by 1000 points, holds the character A.
fn font_session() -> Session {
    let mut s = session(600., 1000.);
    s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
    s
}

fn rectangle(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> u64 {
    let made = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap();
    made["id"].as_u64().unwrap()
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({"ids": ids})).unwrap();
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn bounds(s: &Session, id: u64) -> Rect {
    doc(s).node(NodeId(id)).unwrap().geometric_bounds().unwrap()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The object and the artboard of `ch` in the reply of the command.
fn placed(s: &Session, reply: &Value, ch: char) -> (u64, Rect) {
    let entry = reply["characters"].as_array().unwrap().iter().find(|entry| entry["character"] == json!(ch)).unwrap();
    let board = &doc(s).artboards[usize::try_from(entry["index"].as_u64().unwrap()).unwrap()];
    assert_eq!(board.name, format!("U+{:04X}", u32::from(ch)));
    (entry["id"].as_u64().unwrap(), board.rect)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// Two rows of letters drawn in no special order.
struct Drawn {
    a: u64,
    g: u64,
    o: u64,
    b: u64,
    dot: u64,
}

fn two_rows(s: &mut Session) -> Drawn {
    let dot = rectangle(s, 70., 290., 10., 10.);
    // Round letters reach past the baseline and the top of the others.
    let o = rectangle(s, 150., -2., 60., 104.);
    let b = rectangle(s, 0., 200., 60., 100.);
    let g = rectangle(s, 80., 40., 50., 90.);
    let a = rectangle(s, 0., 0., 60., 100.);
    select(s, &[dot, o, b, g, a]);
    Drawn { a, g, o, b, dot }
}

#[test]
fn art_is_read_in_rows_from_the_left() {
    let mut s = session(600., 400.);
    let drawn = two_rows(&mut s);
    let undo = steps(&s);
    let order = s.execute(ORDER, &json!({})).unwrap();
    let listed: Vec<_> = order["objects"].as_array().unwrap().iter().map(|o| (o["id"].as_u64().unwrap(), o["row"].as_u64().unwrap())).collect();
    assert_eq!(listed, [(drawn.a, 0), (drawn.g, 0), (drawn.o, 0), (drawn.b, 1), (drawn.dot, 1)]);
    assert_eq!(order["objects"][1]["bounds"], json!([80., 40., 50., 90.]));
    assert_eq!(steps(&s), undo);
}

/// The rows of `ids`, by the object.
fn rows(s: &mut Session, ids: &[u64]) -> Vec<(u64, u64)> {
    let order = s.execute(ORDER, &json!({"ids": ids})).unwrap();
    let mut rows: Vec<_> = order["objects"].as_array().unwrap().iter().map(|o| (o["id"].as_u64().unwrap(), o["row"].as_u64().unwrap())).collect();
    rows.sort_unstable();
    rows
}

/// Small art close under a row of tall letters is a row of its own; a mark beside the letters belongs to their row.
#[test]
fn small_art_under_tall_letters_is_its_own_row() {
    let mut s = session(600., 400.);
    let tall = [0., 100.].map(|x| rectangle(&mut s, x, 0., 80., 200.));
    let small = [0., 50., 100.].map(|x| rectangle(&mut s, x, 205., 30., 40.));
    let mut expected: Vec<_> = tall.iter().map(|id| (*id, 0)).chain(small.iter().map(|id| (*id, 1))).collect();
    expected.sort_unstable();
    assert_eq!(rows(&mut s, &[tall, [small[0], small[1]]].concat())[..], expected[..4]);
    assert_eq!(rows(&mut s, &[&tall[..], &small[..]].concat()), expected);

    let underscore = rectangle(&mut s, 200., 210., 60., 10.);
    assert_eq!(rows(&mut s, &[tall[0], tall[1], underscore]), [(tall[0], 0), (tall[1], 0), (underscore, 0)]);
}

/// The bottom of the letter that stands on the baseline is the row's, also when most letters go below it.
#[test]
fn letters_of_other_scripts_stand_on_the_baseline() {
    for (characters, standing) in [("рус", 2), ("ηρα", 2), ("ţęé", 2)] {
        let mut s = session(600., 400.);
        let ids: Vec<u64> = (0..3)
            .map(|n| {
                let below = if n == standing { 0. } else { 30. };
                rectangle(&mut s, 80. * n as f64, 0., 60., 100. + below)
            })
            .collect();
        let reply = s.execute(ADD, &json!({"characters": characters, "ids": ids})).unwrap();
        let (id, board) = placed(&s, &reply, characters.chars().nth(standing).unwrap());
        assert!(close(bounds(&s, id).y1, board.y0 + 0.8 * board.height()), "{characters}");
    }
}

/// Hidden art and guides in a group do not count, as export leaves them out.
#[test]
fn hidden_art_in_a_group_does_not_move_the_letter() {
    let mut s = session(600., 400.);
    let letter = rectangle(&mut s, 100., 100., 60., 100.);
    let sketch = rectangle(&mut s, 0., 0., 300., 300.);
    let line = rectangle(&mut s, 50., 50., 200., 300.);
    select(&mut s, &[letter, sketch, line]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0].0;
    s.execute("object.setProps", &json!({"ids": [sketch], "visible": false})).unwrap();
    s.edit("Guide", |d, _| {
        if let Some(NodeKind::Path { guide, .. }) = d.node_mut(NodeId(line)).map(|node| &mut node.kind) {
            *guide = true;
        }
        Ok(())
    })
    .unwrap();
    let reply = s.execute(ADD, &json!({"characters": "A", "ids": [group]})).unwrap();
    let (_, board) = placed(&s, &reply, 'A');
    let art = bounds(&s, letter);
    assert!(close(art.y1, board.y0 + 0.8 * board.height()), "{art:?} on {board:?}");
    assert!(close(art.x0 - board.x0, board.x1 - art.x1), "{art:?} is centered on {board:?}");
}

/// Live type stands on the baseline by its letters, so that it still does after Create Outlines.
#[test]
fn live_type_is_measured_by_its_letters() {
    let mut s = session(600., 400.);
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "H", "size": 100})).unwrap()["id"].as_u64().unwrap();
    let reply = s.execute(ADD, &json!({"characters": "H", "ids": [id]})).unwrap();
    let (_, board) = placed(&s, &reply, 'H');
    let node = doc(&s).node(NodeId(id)).unwrap();
    let NodeKind::Text(text) = &node.kind else { panic!("{:?} is type", node.kind) };
    let letters = text.xf.transform_rect_bbox(text.ink().unwrap().unwrap());
    let layout = node.geometric_bounds().unwrap();
    assert!(layout.y1 > letters.y1 + 1., "the layout box goes below the letter");
    assert!((letters.y1 - (board.y0 + 0.8 * board.height())).abs() < 0.01, "{letters:?} on {board:?}");
}

/// Turned type is measured by the outlines of its letters and not by its turned box.
#[test]
fn turned_type_stands_on_the_baseline_after_create_outlines() {
    let mut s = session(600., 400.);
    let turned = json!({"x": 100, "y": 200, "text": "O", "size": 100, "rotation": 45});
    let id = s.execute("text.create", &turned).unwrap()["id"].as_u64().unwrap();
    let reply = s.execute(ADD, &json!({"characters": "O", "ids": [id]})).unwrap();
    let (_, board) = placed(&s, &reply, 'O');
    s.execute("type.createOutlines", &json!({})).unwrap();
    let letters = doc(&s).layers.iter().find_map(|layer| layer.geometric_bounds()).unwrap();
    assert!((letters.y1 - (board.y0 + 0.8 * board.height())).abs() < 0.01, "{letters:?} on {board:?}");
}

/// Point type of two lines with an O each, the lower one without paint.
fn half_painted_type(s: &mut Session) -> u64 {
    let id = s.execute("text.create", &json!({"x": 100, "y": 200, "text": "O\nO", "size": 100})).unwrap()["id"].as_u64().unwrap();
    s.edit("Clear a letter", |d, _| {
        if let Some(NodeKind::Text(text)) = d.node_mut(NodeId(id)).map(|node| &mut node.kind) {
            let painted = text.first_style();
            let unpainted = vectorcraft_doc::CharStyle { fill: vectorcraft_color::Paint::None, ..painted.clone() };
            text.runs = vec![vectorcraft_doc::TextRun::new("O", painted), vectorcraft_doc::TextRun::new("\nO", unpainted)];
        }
        Ok(())
    })
    .unwrap();
    id
}

/// The boxes of the letters of the type `id`, from the first to the last.
fn letters(s: &Session, id: u64) -> Vec<Rect> {
    let NodeKind::Text(text) = &doc(s).node(NodeId(id)).unwrap().kind else { panic!("the art is still type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
    layout.glyphs.iter().filter_map(|glyph| PathData::from_bezpath(&glyph.outline).transformed(text.xf).bounds()).collect()
}

/// Letters without paint do not become art, so they do not move the painted ones off the baseline.
#[test]
fn unpainted_letters_do_not_place_the_type() {
    let mut s = session(600., 400.);
    let id = half_painted_type(&mut s);
    let reply = s.execute(ADD, &json!({"characters": "O", "ids": [id]})).unwrap();
    let (_, board) = placed(&s, &reply, 'O');
    let letter = letters(&s, id)[0];
    assert!((letter.y1 - (board.y0 + 0.8 * board.height())).abs() < 0.01, "{letter:?} on {board:?}");
}

/// The fill of a group or layer paints the letters in it that have no paint, so the lowest one stands on the baseline.
#[test]
fn letters_that_a_group_or_layer_paints_place_the_type() {
    for (layer_paints, add_group) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut s = session(600., 400.);
        let id = half_painted_type(&mut s);
        select(&mut s, &[id]);
        s.execute("object.group", &json!({})).unwrap();
        let group = s.doc().unwrap().selection.objects[0];
        let painter = if layer_paints { doc(&s).ancestry(group).unwrap()[0] } else { group };
        s.edit("Fill around the letters", |d, _| {
            d.node_mut(painter).unwrap().appearance = vectorcraft_doc::Appearance::default_art().into();
            Ok(())
        })
        .unwrap();
        let added = if add_group { group.0 } else { id };
        let reply = s.execute(ADD, &json!({"characters": "O", "ids": [added]})).unwrap();
        let (_, board) = placed(&s, &reply, 'O');
        let letters = letters(&s, id);
        assert_eq!(letters.len(), 2, "{letters:?}");
        let lowest = letters[1];
        assert!(
            (lowest.y1 - (board.y0 + 0.8 * board.height())).abs() < 0.01,
            "layer paints: {layer_paints}, group added: {add_group}, {lowest:?} on {board:?}"
        );
    }
}

#[test]
fn selected_art_becomes_characters_on_one_baseline() {
    let mut s = session(600., 400.);
    let drawn = two_rows(&mut s);
    let before: Vec<Rect> = [drawn.a, drawn.g, drawn.o, drawn.b, drawn.dot].iter().map(|id| bounds(&s, *id)).collect();
    let undo = steps(&s);
    let reply = s.execute(ADD, &json!({"characters": "Ag O\nB."})).unwrap();
    assert_eq!(reply["scale"], json!(100.));
    assert_eq!(reply["issues"], json!([]));
    let glyphs = ['A', 'g', 'O', 'B', '.'].map(|ch| placed(&s, &reply, ch));
    assert_eq!(glyphs.map(|(id, _)| id), [drawn.a, drawn.g, drawn.o, drawn.b, drawn.dot]);

    let height = glyphs[0].1.height();
    // The parts below the baseline: only the g and the round O have one.
    for ((id, board), below) in glyphs.iter().zip([0., 30., 2., 0., 0.]) {
        let art = bounds(&s, *id);
        let (outside, slack) = (board.union(art), board.inflate(1e-6, 1e-6));
        assert!(slack.intersect(outside) == outside, "{board:?} holds {art:?}");
        assert!(close(board.height(), height), "the artboards have one height");
        assert!(close(art.y1 - below, board.y0 + 0.8 * height), "{art:?} stands on the baseline of {board:?}");
        let margins = (art.x0 - board.x0, board.x1 - art.x1);
        assert!(close(margins.0, 0.05 * height) && close(margins.1, margins.0), "{margins:?}");
    }
    let boards: Vec<Rect> = doc(&s).artboards.iter().map(|board| board.rect).collect();
    for (index, board) in boards.iter().enumerate() {
        assert!(boards[index + 1..].iter().all(|other| board.intersect(*other).size().min_side() <= 0.), "{boards:?}");
    }
    let coverage = s.execute("document.fontCoverage", &json!({"characters": "AgOB."})).unwrap();
    assert_eq!(coverage["missing"], json!([]));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 5);

    assert_eq!(steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc(&s).artboards.len(), 1);
    let after: Vec<Rect> = [drawn.a, drawn.g, drawn.o, drawn.b, drawn.dot].iter().map(|id| bounds(&s, *id)).collect();
    assert_eq!(after, before);
}

#[test]
fn a_group_is_one_character() {
    let mut s = session(600., 400.);
    let dot = rectangle(&mut s, 0., 0., 10., 10.);
    let stem = rectangle(&mut s, 0., 20., 10., 80.);
    select(&mut s, &[dot, stem]);
    let error = s.execute(ADD, &json!({"characters": "i"})).unwrap_err().to_string();
    assert!(error.contains("Objects: 2, characters: 1"), "{error}");
    s.execute("object.group", &json!({})).unwrap();
    let reply = s.execute(ADD, &json!({"characters": "i"})).unwrap();
    let (_, board) = placed(&s, &reply, 'i');
    let (dot, stem) = (bounds(&s, dot), bounds(&s, stem));
    assert!(close(stem.y0 - dot.y1, 10.) && close(stem.x0, dot.x0), "the parts keep their places: {dot:?} {stem:?}");
    assert!(board.x0 < dot.x0 && board.y0 < dot.y0 && board.y1 > stem.y1, "{board:?}");
}

#[test]
fn art_takes_the_size_of_the_font_it_joins() {
    let mut s = font_session();
    // 1,600 points do not fit the 800 above the baseline.
    let tall = rectangle(&mut s, 3000., 0., 400., 1600.);
    let low = rectangle(&mut s, 3500., 1000., 200., 600.);
    select(&mut s, &[tall, low]);
    let error = s.execute(ADD, &json!({"characters": "Bn", "scale": 60})).unwrap_err().to_string();
    assert!(error.contains("The largest scale that fits is"), "{error}");
    let stroke = doc(&s).node(NodeId(low)).unwrap().appearance.stroke_width();
    let reply = s.execute(ADD, &json!({"characters": "Bn"})).unwrap();
    let scale = reply["scale"].as_f64().unwrap();
    assert!(close(scale, 50.), "{scale}");
    let (_, board) = placed(&s, &reply, 'B');
    assert!(close(board.height(), doc(&s).artboards[0].rect.height()));
    assert!(close(bounds(&s, tall).height(), 1600. * scale / 100.) && close(bounds(&s, low).height(), 600. * scale / 100.));
    let scaled = doc(&s).node(NodeId(low)).unwrap().appearance.stroke_width();
    assert!(stroke > 0. && close(scaled, stroke * scale / 100.), "{stroke} {scaled}");

    assert_eq!(reply["issues"], json!([]), "art that fills its artboard stays inside it");

    // Art that fits keeps its size, and a given scale is used.
    let small = rectangle(&mut s, 3000., 3000., 50., 100.);
    let again = rectangle(&mut s, 3000., 4000., 50., 100.);
    let reply = s.execute(ADD, &json!({"characters": "C", "ids": [small]})).unwrap();
    assert_eq!(reply["scale"], json!(100.));
    assert!(close(bounds(&s, small).height(), 100.));
    s.execute(ADD, &json!({"characters": "D", "ids": [again], "scale": 300})).unwrap();
    assert!(close(bounds(&s, again).height(), 300.));
}

#[test]
fn a_copy_leaves_the_art_where_it_is() {
    let mut s = session(600., 400.);
    let art = rectangle(&mut s, 0., 0., 60., 100.);
    select(&mut s, &[art]);
    let before = bounds(&s, art);
    let reply = s.execute(ADD, &json!({"characters": "I", "art": "copy"})).unwrap();
    let (id, board) = placed(&s, &reply, 'I');
    assert_ne!(id, art);
    assert_eq!(bounds(&s, art), before);
    assert!(board.contains(bounds(&s, id).center()));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(id)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(doc(&s).node(NodeId(id)).is_none() && doc(&s).artboards.len() == 1);
}

#[test]
fn given_objects_take_the_characters_in_the_order_given() {
    let mut s = session(600., 400.);
    let left = rectangle(&mut s, 0., 0., 60., 100.);
    let right = rectangle(&mut s, 80., 0., 60., 100.);
    let reply = s.execute(ADD, &json!({"characters": "AB", "ids": [right, left]})).unwrap();
    assert_eq!((placed(&s, &reply, 'A').0, placed(&s, &reply, 'B').0), (right, left));
}

#[test]
fn given_objects_are_listed_in_reading_order() {
    let mut s = session(600., 400.);
    let left = rectangle(&mut s, 0., 0., 60., 100.);
    let right = rectangle(&mut s, 80., 0., 60., 100.);
    let order = s.execute(ORDER, &json!({"ids": [right, left]})).unwrap();
    let listed: Vec<_> = order["objects"].as_array().unwrap().iter().map(|object| object["id"].as_u64().unwrap()).collect();
    assert_eq!(listed, [left, right]);
}

/// Objects inside another one of them belong to its character, and the order is that on the page.
#[test]
fn dropped_objects_are_read_like_the_selection() {
    let mut s = session(600., 400.);
    let dot = rectangle(&mut s, 80., 0., 10., 10.);
    let stem = rectangle(&mut s, 80., 20., 10., 80.);
    select(&mut s, &[dot, stem]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let left = NodeId(rectangle(&mut s, 0., 0., 60., 100.));
    let items = art_in_reading_order(&s, Some(&[NodeId(stem), group, left])).unwrap();
    assert_eq!(items.iter().map(|item| item.id).collect::<Vec<_>>(), [left, group]);
}

/// A path of a compound path that is dropped, as the Direct Selection tool drags it, brings the whole of it.
#[test]
fn a_dropped_part_of_a_compound_path_brings_the_whole() {
    let mut s = session(600., 400.);
    let outer = rectangle(&mut s, 0., 0., 60., 100.);
    let inner = rectangle(&mut s, 20., 20., 20., 60.);
    s.execute("object.compoundPath.make", &json!({"ids": [outer, inner]})).unwrap();
    let compound = doc(&s).parent_of(NodeId(outer)).unwrap();
    let items = art_in_reading_order(&s, Some(&[NodeId(outer)])).unwrap();
    assert_eq!(items.iter().map(|item| item.id).collect::<Vec<_>>(), [compound]);
}

/// Letters aligned to the pixel grid stand on the baseline too, which is seldom on a whole pixel.
#[test]
fn pixel_aligned_art_stands_on_the_baseline() {
    let mut s = session(600., 400.);
    let art = rectangle(&mut s, 0., 0., 60., 101.);
    let inside = rectangle(&mut s, 80., 0., 60., 101.);
    s.execute("object.setPixelAligned", &json!({"ids": [art, inside]})).unwrap();
    select(&mut s, &[inside]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0].0;
    let reply = s.execute(ADD, &json!({"characters": "HI", "ids": [art, group]})).unwrap();
    for (ch, id) in [('H', art), ('I', inside)] {
        let (_, board) = placed(&s, &reply, ch);
        assert!(close(bounds(&s, id).y1, board.y0 + 0.8 * board.height()), "{ch}: {:?} on {board:?}", bounds(&s, id));
    }
}

#[test]
fn given_font_settings_replace_the_saved_ones() {
    let mut s = session(600., 400.);
    let art = rectangle(&mut s, 0., 0., 60., 100.);
    for (p, message) in [
        (json!({"characters": "A", "ids": [art], "baseline": 1001}), "baseline must be a whole number from 0 to 1000"),
        (json!({"characters": "A", "ids": [art], "margin": "50"}), "margin must be a whole number from 0 to 500"),
        (json!({"characters": "A", "ids": [art], "autoSpace": 1}), "`autoSpace` must be true or false"),
    ] {
        refused(&mut s, &p, message);
    }
    let reply = s.execute(ADD, &json!({"characters": "A", "ids": [art], "baseline": 700, "margin": 100})).unwrap();
    let (_, board) = placed(&s, &reply, 'A');
    let art = bounds(&s, art);
    assert!(close(art.y1, board.y0 + 0.7 * board.height()), "{art:?} on {board:?}");
    assert!(close(art.x0 - board.x0, 0.1 * board.height()), "{art:?} on {board:?}");
}

#[test]
fn art_that_cannot_export_yet_is_reported() {
    let mut s = session(600., 400.);
    let open = s.execute("path.create", &json!({"d": "M 200 0 L 260 0 L 260 100"})).unwrap()["id"].as_u64().unwrap();
    let text = s.execute("text.create", &json!({"x": 300, "y": 100, "text": "w", "size": 100})).unwrap()["id"].as_u64().unwrap();
    let ready = rectangle(&mut s, 0., 0., 60., 100.);
    let reply = s.execute(ADD, &json!({"characters": "VWI", "ids": [open, text, ready]})).unwrap();
    let issues: Vec<_> =
        reply["issues"].as_array().unwrap().iter().map(|issue| (issue["character"].as_str().unwrap(), issue["message"].as_str().unwrap())).collect();
    assert!(issues.contains(&("V", "Close all paths on this artboard.")), "{issues:?}");
    assert!(issues.contains(&("W", "Convert the artwork to paths.")), "{issues:?}");
    assert!(issues.iter().all(|(ch, _)| *ch != "I"), "{issues:?}");
}

/// A connector between two shapes that stay goes to its glyph artboard, alone and in a group.
#[test]
fn a_connector_leaves_its_shapes() {
    for grouped in [false, true] {
        let mut s = session(600., 400.);
        let (from, to) = (rectangle(&mut s, 0., 0., 40., 40.), rectangle(&mut s, 100., 100., 40., 40.));
        let ends = json!({"start": {"object": from, "port": "right"}, "end": {"object": to, "port": "left"}});
        let connector = s.execute("connector.create", &ends).unwrap()["id"].as_u64().unwrap();
        let drawn = bounds(&s, connector);
        assert!(close(drawn.width(), 60.) && close(drawn.height(), 100.), "{drawn:?}");
        select(&mut s, &[connector]);
        if grouped {
            let dot = rectangle(&mut s, 60., 60., 5., 5.);
            select(&mut s, &[connector, dot]);
            s.execute("object.group", &json!({})).unwrap();
        }
        let reply = s.execute(ADD, &json!({"characters": "N"})).unwrap();
        let (_, board) = placed(&s, &reply, 'N');
        let line = bounds(&s, connector);
        assert_eq!(board.union(line), board, "the line is on its artboard");
        assert!(close(line.width(), drawn.width()) && close(line.height(), drawn.height()), "{line:?}");
        assert!(close(bounds(&s, from).x0, 0.) && close(bounds(&s, to).x0, 100.), "the shapes stay");
    }
}

/// A level line has no height, so its artboard takes the line's width as its height, and the open path is reported.
#[test]
fn a_dash_drawn_as_a_line_starts_a_font() {
    let mut s = session(600., 400.);
    let dash = s.execute("path.create", &json!({"d": "M 0 0 L 60 0"})).unwrap()["id"].as_u64().unwrap();
    refused(&mut s, &json!({"characters": "-", "ids": [dash], "baseline": 1000}), "baseline leaves no room");
    let reply = s.execute(ADD, &json!({"characters": "-", "ids": [dash], "scale": 200})).unwrap();
    let (_, board) = placed(&s, &reply, '-');
    let line = bounds(&s, dash);
    assert!(close(board.height(), 120.) && close(line.width(), 120.), "{board:?} {line:?}");
    assert_eq!(board.union(line), board, "the line is on its artboard");
    let open = |issue: &Value| issue["character"] == "-" && issue["message"] == "Close all paths on this artboard.";
    assert!(reply["issues"].as_array().unwrap().iter().any(open), "{reply}");
}

/// Runs the command and checks that it fails with `message` and changes nothing.
fn refused(s: &mut Session, p: &Value, message: &str) {
    let (before, undo) = (s.doc().unwrap().doc.clone(), steps(s));
    let error = s.execute(ADD, p).unwrap_err().to_string();
    assert!(error.contains(message), "{p}: {error}");
    assert!(*doc(s) == *before && steps(s) == undo, "{p} changed the document");
}

#[test]
fn wrong_characters_and_options_change_nothing() {
    let mut s = font_session();
    let first = rectangle(&mut s, 2000., 0., 60., 100.);
    let second = rectangle(&mut s, 2100., 0., 60., 100.);
    select(&mut s, &[first, second]);
    for (p, message) in [
        (json!({}), "Enter a character for each object."),
        (json!({"characters": 5}), "`characters` must be a string"),
        (json!({"characters": "B"}), "Objects: 2, characters: 1"),
        (json!({"characters": "BCD"}), "Objects: 2, characters: 3"),
        (json!({"characters": "BB"}), "B is there twice"),
        (json!({"characters": "BA"}), "An artboard already maps to A."),
        (json!({"characters": "B\u{7}"}), "U+0007"),
        (json!({"characters": "BC", "art": "link"}), "`art` must be one of move, copy"),
        (json!({"characters": "BC", "scale": 0}), "from 1 to 10,000"),
        (json!({"characters": "BC", "scale": "50"}), "`scale` must be a number"),
        (json!({"characters": "BC", "ids": [first, first]}), "List each object once"),
        (json!({"characters": "B", "ids": [999_999]}), "no such object id"),
        (json!({"characters": "BC", "ids": []}), "Select the art to add."),
    ] {
        refused(&mut s, &p, message);
    }
    select(&mut s, &[]);
    refused(&mut s, &json!({"characters": "BC"}), "Select the art to add.");
}

#[test]
fn art_that_is_no_loose_object_is_refused() {
    let mut s = session(600., 400.);
    let locked = rectangle(&mut s, 0., 0., 60., 100.);
    s.execute("object.setProps", &json!({"ids": [locked], "locked": true})).unwrap();
    let hidden = rectangle(&mut s, 100., 0., 60., 100.);
    s.execute("object.setProps", &json!({"ids": [hidden], "visible": false})).unwrap();
    let guide = rectangle(&mut s, 200., 0., 60., 100.);
    select(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    let clipped = rectangle(&mut s, 300., 0., 60., 100.);
    let clip = rectangle(&mut s, 300., 0., 60., 100.);
    let clip_group = s.execute("object.clippingMask.make", &json!({"ids": [clipped, clip]})).unwrap();
    let layer = doc(&s).layers[0].id.0;
    for (id, message) in [
        (locked, "is locked or hidden"),
        (hidden, "is locked or hidden"),
        (guide, "is a guide"),
        (clipped, "is part of a clipping group"),
        (layer, "A layer can't be a character"),
    ] {
        refused(&mut s, &json!({"characters": "A", "ids": [id]}), message);
    }
    // The whole clipping group is loose art.
    let group = doc(&s).ancestry(NodeId(clipped)).unwrap().iter().rev().nth(1).copied().unwrap();
    assert!(s.execute(ADD, &json!({"characters": "A", "ids": [group.0]})).is_ok(), "{clip_group}");
}

/// A graph draws its art anew from its data, so a part of it is not taken out.
#[test]
fn a_part_of_a_graph_is_refused() {
    let mut s = session(600., 400.);
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 0, "y": 0, "width": 120, "height": 80, "rows": [[1, 2]]})).unwrap();
    let graph = doc(&s).node(NodeId(graph["id"].as_u64().unwrap())).unwrap();
    let part = graph.children().unwrap().iter().find(|part| part.geometric_bounds().is_some()).unwrap().id.0;
    refused(&mut s, &json!({"characters": "I", "ids": [part]}), "a live object. Release that first.");
}

/// An Objects on Path group keeps a place for each of its objects, so one of them is not taken out.
#[test]
fn an_object_on_a_path_is_refused() {
    let mut s = session(600., 400.);
    let path = rectangle(&mut s, 0., 0., 200., 100.);
    let object = rectangle(&mut s, 300., 0., 20., 20.);
    let group = s.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": [object]})).unwrap();
    for id in [path, object] {
        refused(&mut s, &json!({"characters": "A", "ids": [id]}), "a live object. Release that first.");
    }
    assert!(s.execute(ADD, &json!({"characters": "A", "ids": [group["id"]]})).is_ok(), "the whole group is loose art");
}

/// Global Edit would move the similar objects as well.
#[test]
fn global_edit_is_stopped_first() {
    let mut s = session(600., 400.);
    let square = rectangle(&mut s, 0., 0., 100., 100.);
    rectangle(&mut s, 300., 0., 100., 100.);
    select(&mut s, &[square]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["active"], json!(true));
    let p = json!({"characters": "A", "ids": [square]});
    refused(&mut s, &p, "Stop Global Edit first.");
    s.execute("select.globalEdit", &json!({})).unwrap();
    s.execute(ADD, &p).unwrap();
}

/// The new characters are checked with the saved font features, and features that can't be read leave a warning.
#[test]
fn the_new_characters_are_checked_with_the_saved_font_features() {
    for (features, issue, warning) in [
        (json!({"weightMasters": "A=B"}), Some("contour counts"), None),
        (json!({"weightMasters": ""}), None, None),
        (json!({"weightMasters": 1}), None, Some("weightMasters must be text.")),
        // Z has no artboard, so the weight masters are not compared.
        (json!({"weightMasters": "A=Z"}), None, Some("Z")),
        (json!({"variationSequences": [{"base": "A", "selector": "\u{FE00}", "glyph": "A.alt"}]}), None, Some("A.alt")),
    ] {
        let mut s = session(600., 400.);
        s.edit("Font settings", |d, _| {
            d.unknown.insert(KEY.into(), json!({"features": features}));
            Ok(())
        })
        .unwrap();
        let square = rectangle(&mut s, 0., 0., 100., 100.);
        let round = s.execute("shape.ellipse", &json!({"x": 200, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        let reply = s.execute(ADD, &json!({"characters": "AB", "ids": [square, round]})).unwrap();
        let found: Vec<_> = reply["issues"].as_array().unwrap().iter().map(|found| found["message"].as_str().unwrap()).collect();
        assert_eq!(found.is_empty(), issue.is_none(), "{features}: {reply}");
        assert!(issue.is_none_or(|issue| found.iter().any(|found| found.contains(issue))), "{features}: {reply}");
        let said = reply["warning"].as_str();
        assert_eq!(said.is_some(), warning.is_some(), "{features}: {reply}");
        assert!(warning.is_none_or(|warning| said.is_some_and(|said| said.contains(warning))), "{features}: {reply}");
    }
}

/// The opacity mask of a group stays where it is, so art moved out of its reach would not show.
#[test]
fn art_in_masked_art_is_refused_while_the_mask_is_on() {
    let mut s = session(600., 400.);
    let art = rectangle(&mut s, 0., 0., 60., 100.);
    let other = rectangle(&mut s, 80., 0., 60., 100.);
    let mask = rectangle(&mut s, 0., 0., 140., 100.);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, other, mask]})).unwrap();
    let p = json!({"characters": "A", "ids": [art]});
    refused(&mut s, &p, "is part of a clipping group, masked art");
    let group = doc(&s).parent_of(NodeId(art)).unwrap();
    s.execute("transparency.disableOpacityMask", &json!({"ids": [group.0]})).unwrap();
    let reply = s.execute(ADD, &p).unwrap();
    assert_eq!(placed(&s, &reply, 'A').0, art);
}

#[test]
fn a_font_that_leaves_no_room_for_the_art_refuses_it() {
    let mut s = session(600., 400.);
    let square = rectangle(&mut s, 0., 0., 100., 100.);
    let wide = rectangle(&mut s, 0., 200., 10_000., 1.);
    refused(&mut s, &json!({"characters": "A", "ids": [wide]}), "too wide or too narrow");
    let settings = |s: &mut Session, value: Value| {
        s.edit("Font settings", |d, _| {
            d.unknown.insert(KEY.into(), value);
            Ok(())
        })
        .unwrap();
    };
    settings(&mut s, json!({"baseline": 0}));
    refused(&mut s, &json!({"characters": "A", "ids": [square]}), "baseline leaves no room");
    settings(&mut s, json!({"margin": 900}));
    refused(&mut s, &json!({"characters": "A", "ids": [square]}), "margin must be a whole number from 0 to 500");
    settings(&mut s, json!({"sequence": "B"}));
    refused(&mut s, &json!({"characters": "A", "ids": [square]}), "Rename each glyph artboard");
}

#[test]
fn at_most_a_thousand_objects_are_added_at_a_time() {
    let mut s = session(600., 400.);
    let ids: Vec<u64> = s
        .edit("Draw", |d, _| {
            let layer = d.layers[0].id;
            (0..=MAX_ADDED_GLYPH_ARTBOARDS)
                .map(|n| {
                    let square = craft_geom::shapes::rectangle(Rect::new(n as f64, 0., n as f64 + 1., 1.));
                    let node = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
                    Ok(d.insert(Some(layer), usize::MAX, node)?.0)
                })
                .collect::<Result<_>>()
        })
        .unwrap();
    let characters: String = ('\u{4E00}'..).take(ids.len()).collect();
    refused(&mut s, &json!({"characters": characters, "ids": ids}), "at most 1,000");
}

/// Typing that was not in the document yet is kept when it makes the art too wide for a character.
#[test]
fn typing_stays_when_the_art_is_then_refused() {
    let mut s = font_session();
    s.prefs.real_time_drawing = false;
    let id = s.execute("text.create", &json!({"x": 580, "y": 500, "text": "I", "size": 100})).unwrap()["id"].as_u64().unwrap();
    let view = crate::ViewInfo::default();
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
    let short = bounds(&s, id);
    s.tool_text(&"W".repeat(400), view).unwrap();
    crate::tests::unapply_typing(&mut s);
    assert!(s.execute(ADD, &json!({"characters": "I", "ids": [id]})).is_err());
    assert!(!edit::typing_in_progress(&s), "the typing ended");
    assert!(bounds(&s, id).width() > 100. * short.width(), "the typing is kept: {short:?} {:?}", bounds(&s, id));
    assert_eq!(doc(&s).artboards.len(), 1);
}

/// The new artboards stay clear of the typing in progress, also where its edit is not in the document yet.
#[test]
fn the_artboards_avoid_typing_in_progress() {
    for applied in [true, false] {
        let mut s = font_session();
        s.prefs.real_time_drawing = false;
        let art = rectangle(&mut s, 0., 2000., 60., 100.);
        // Right of the artboard, where the next one would go.
        let id = s.execute("text.create", &json!({"x": 580, "y": 500, "text": "I", "size": 100})).unwrap()["id"].as_u64().unwrap();
        let view = crate::ViewInfo::default();
        s.select_tool("type", view).unwrap();
        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        let short = bounds(&s, id);
        s.tool_text(&"W".repeat(20), view).unwrap();
        if !applied {
            crate::tests::unapply_typing(&mut s);
        }
        assert!(edit::typing_in_progress(&s), "still typing");
        s.execute(ADD, &json!({"characters": "B", "ids": [art]})).unwrap();
        let grown = bounds(&s, id);
        assert!(grown.x1 > short.x1 + 100., "the typing is kept: {short:?} {grown:?}");
        let board = doc(&s).artboards[1].rect;
        assert!(board.intersect(grown).area() <= 0., "{board:?} overlaps {grown:?}");
    }
}
