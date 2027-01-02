//! A `.ai` file with a perspective grid opens with that grid and with its objects on the grid's
//! planes. The files are written here from scratch.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_testkit::ai;
use vectorcraft_testkit::invariants::json_approx_eq;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane, attached_roots, attachment};

use crate::*;

/// The file `bytes`, opened under the name `name` with the parameters `params`, and the command's reply.
fn opened_file(name: &str, bytes: &[u8], mut params: Value) -> (Session, Value) {
    params["name"] = json!(name);
    params["dataBase64"] = json!(vectorcraft_format::base64_encode(bytes));
    let mut s = Session::new();
    let r = s.execute("document.open", &params).unwrap();
    (s, r)
}

/// A `.ai` with the editing data `data` whose page draws `page` (PDF content).
fn opened_beside(data: &str, page: &str) -> Session {
    opened_file("grid.ai", &ai::ai(data.as_bytes(), page), json!({})).0
}

/// A `.ai` with the editing data `data`, saved without its PDF part.
fn opened(data: &str) -> Session {
    opened_beside(data, "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET")
}

fn grid(s: &Session) -> Option<PerspectiveGrid> {
    PerspectiveGrid::from_doc(&s.doc().unwrap().doc)
}

/// The objects of the only layer, in the file's order.
fn objects(s: &Session) -> Vec<Node> {
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.layers.len(), 1);
    doc.layers[0].children().unwrap().iter().map(|n| Node::clone(n)).collect()
}

/// A red square of 5 pt with its corner at `x`, 50, followed by the dictionary `dict`.
fn square(x: f64, dict: &str) -> String {
    format!("0 1 1 0 1 0 0 Xa\n{}f\n{dict}", ai::rect(x, 50.0, x + 5.0, 55.0))
}

/// `entries` with `changes` in place of the entries of their keys, or added.
fn with(mut entries: Vec<(&'static str, String)>, changes: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    for (key, value) in changes {
        match entries.iter_mut().find(|(k, _)| k == key) {
            Some(e) => e.1 = value.to_string(),
            None => entries.push((key, value.to_string())),
        }
    }
    entries
}

/// A one-point grid of the page of [`ai::perspective_file`]: the horizon at y 30, the ground at y
/// 80, the vanishing point at x 100 and the side wall at x 50.
fn one_point_grid() -> Vec<(&'static str, String)> {
    vec![
        ("Type", "1 /Int".into()),
        ("HorizonHeight", "50 /Real".into()),
        ("LeftVanishingPoint", ai::grid_point(100.0, 30.0)),
        ("LeftPlaneBottomPoint", ai::grid_point(50.0, 80.0)),
        ("LeftPlaneTopPoint", ai::grid_point(50.0, 10.0)),
        ("LeftPlaneCellExtent", ai::grid_point(75.0, 55.0)),
        ("CellSize", "4 /Real".into()),
        ("CellCount", "15 /Real".into()),
        ("ShowHide", "1 /Bool".into()),
    ]
}

fn near(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < 1e-6, "{what}: {got}, not {want}");
}

fn near_point(got: Option<Point>, want: (f64, f64), what: &str) {
    let got = got.unwrap_or_else(|| panic!("{what}: no point"));
    assert!((got - Point::from(want)).hypot() < 1e-6, "{what}: {got:?}, not {want:?}");
}

#[test]
fn a_two_point_grid_opens_with_its_definition() {
    let entries = with(
        ai::two_point_grid(),
        &[
            ("ActivePlane", "1 /Int"),
            ("Snap", "0 /Bool"),
            ("Scale", "1 4 /RealPoint"),
            ("LeftOpacity", "40 /Real"),
            ("RightOpacity", "70 /Real"),
            ("LeftRed", "0 /Int"),
            ("LeftGreen", "32896 /Int"),
            ("LeftBlue", "65535 /Int"),
            ("FloorRed", "65535 /Int"),
            ("FloorGreen", "257 /Int"),
            ("FloorBlue", "0 /Int"),
        ],
    );
    let g = grid(&opened(&ai::perspective_file(&entries, &square(10.0, "")))).expect("the file's grid");
    g.validate().unwrap();
    assert_eq!((g.kind, g.plane, g.visible, g.snap, g.scale), (2, Plane::Right, true, false, [1.0, 4.0]));
    assert_eq!((g.origin, g.horizon, g.vp_left, g.vp_right), ([100.0, 80.0], 30.0, -20.0, 140.0));
    assert_eq!((g.cell, g.height, g.opacity), (4.0, 60.0, 40.0));
    assert_eq!((g.left_color.hex(), g.ground_color.hex()), ("#0080ff".to_string(), "#ff0100".to_string()));
    // The file gives no colors for the right wall: it keeps the default.
    assert_eq!(g.right_color, PerspectiveGrid::normal(2, craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0)).right_color);
    assert_eq!((g.left_offset, g.right_offset, g.ground_offset), (0.0, 0.0, 0.0));
    near(g.station().x, 100.0, "the center of vision");
    near(g.distance, 40.0 * 3f64.sqrt(), "the viewing distance");
    // The gridlines end at the points the file gives, half and a quarter of the way to the
    // vanishing points.
    near_point(g.to_page(Plane::Left, Point::new(g.extent, 0.0)), (40.0, 55.0), "the left wall's end");
    near_point(g.to_page(Plane::Right, Point::new(g.right_extent(), 0.0)), (110.0, 67.5), "the right wall's end");
}

#[test]
fn a_hidden_grid_stays_hidden_and_a_file_without_a_grid_gets_none() {
    let hidden = with(ai::two_point_grid(), &[("ShowHide", "0 /Bool"), ("ActivePlane", "3 /Int")]);
    let g = grid(&opened(&ai::perspective_file(&hidden, &square(10.0, "")))).unwrap();
    assert_eq!((g.visible, g.plane, g.origin), (false, Plane::None, [100.0, 80.0]));
    let s = opened(&ai::perspective_file(&[], &square(10.0, &ai::on_plane(0, 0.0))));
    assert!(grid(&s).is_none());
    assert_eq!(attachment(&objects(&s)[0]), None);
}

/// A wall moved along the ground line, seen from above, is as far from its first place as the
/// distance times the sine of its angle to the page (30° for the left wall, 60° for the right).
#[test]
fn moved_planes_and_the_objects_on_them_open_at_their_depths() {
    let entries = with(
        ai::two_point_grid(),
        &[("LeftPlaneBottomPoint", &ai::grid_point(110.0, 75.0)), ("RightPlaneBottomPoint", &ai::grid_point(94.0, 75.0)), ("FloorOffset", "5 /Real")],
    );
    let art = [
        square(10.0, &ai::on_plane(0, 10.0)),
        square(20.0, &ai::on_plane(1, -6.0)),
        square(30.0, &ai::on_plane(2, 5.0)),
        square(40.0, &ai::on_plane(0, 0.0)),
        // An object that is on no plane still says how far one was moved.
        square(50.0, "%_/ArtDictionary :\n%_10 /Real (ArtGridPlaneOffset) ,\n%_;\n%_\n"),
        square(60.0, &ai::on_plane(3, 0.0)),
    ]
    .concat();
    let s = opened(&ai::perspective_file(&entries, &art));
    let g = grid(&s).unwrap();
    g.validate().unwrap();
    let (left, right) = (5.0, 3.0 * 3f64.sqrt());
    near(g.left_offset, left, "the left wall");
    near(g.right_offset, right, "the right wall");
    near(g.ground_offset, 5.0, "the floor");
    // The moved left wall meets the ground line where the file has it, 10 pt along the page from the
    // corner: 10 cos 30° behind it along the wall.
    near_point(g.to_plane(Plane::Left, Point::new(110.0, 80.0)), (-5.0 * 3f64.sqrt(), 0.0), "on the left wall");
    near_point(g.to_plane(Plane::Right, Point::new(94.0, 80.0)), (-3.0, 0.0), "on the right wall");
    let at: Vec<_> = objects(&s).iter().map(attachment).collect();
    for (at, want) in at.iter().zip([(Plane::Left, left), (Plane::Right, right), (Plane::Ground, 5.0), (Plane::Left, 0.0)]) {
        let (plane, depth) = at.expect("on a plane");
        assert_eq!(plane, want.0);
        near(depth, want.1, "the object's depth");
    }
    assert_eq!(at[4..], [None, None]);
}

/// The one wall of a one-point grid recedes: that is the document's right plane.
#[test]
fn a_one_point_grid_opens_with_its_side_wall_as_the_right_plane() {
    let entries = with(
        one_point_grid(),
        &[
            ("LeftPlaneBottomPoint", &ai::grid_point(58.0, 77.0)),
            ("FloorOffset", "3 /Real"),
            ("LeftRed", "65535 /Int"),
            ("LeftGreen", "0 /Int"),
            ("LeftBlue", "0 /Int"),
        ],
    );
    let art = [square(10.0, &ai::on_plane(0, 8.0)), square(20.0, &ai::on_plane(2, 3.0)), square(30.0, &ai::on_plane(1, 0.0))].concat();
    let s = opened(&ai::perspective_file(&entries, &art));
    let g = grid(&s).unwrap();
    g.validate().unwrap();
    assert_eq!((g.kind, g.plane, g.origin, g.horizon, g.vp_left), (1, Plane::Right, [50.0, 80.0], 30.0, 100.0));
    assert_eq!((g.distance, g.height, g.right_offset, g.ground_offset), (50.0, 70.0, 8.0, 3.0));
    assert_eq!(g.right_color.hex(), "#ff0000");
    let first_place = PerspectiveGrid { right_offset: 0.0, ..g.clone() };
    near_point(first_place.to_page(Plane::Right, Point::new(g.right_extent(), 0.0)), (75.0, 55.0), "the wall's end");
    let at: Vec<_> = objects(&s).iter().map(attachment).collect();
    assert_eq!(at, [Some((Plane::Right, 8.0)), Some((Plane::Ground, 3.0)), None]);
}

/// Vertical lines meet below the page here, so the floor moves up by going away from that point.
#[test]
fn a_three_point_grid_opens_with_its_third_vanishing_point_and_raised_floor() {
    let entries = with(
        ai::two_point_grid(),
        &[
            ("Type", "3 /Int"),
            ("FloorVanishingPoint", &ai::grid_point(100.0, 180.0)),
            ("LeftPlaneTopPoint", &ai::grid_point(100.0, 130.0)),
            ("FloorOffset", "10 /Real"),
        ],
    );
    let s = opened(&ai::perspective_file(&entries, &square(10.0, &ai::on_plane(2, 10.0))));
    let g = grid(&s).unwrap();
    g.validate().unwrap();
    assert_eq!((g.kind, g.vp_vertical), (3, [100.0, 180.0]));
    near_point(g.to_page(Plane::Ground, Point::ZERO), (100.0, 70.0), "the raised floor's corner");
    near_point(g.to_page(Plane::Left, Point::new(0.0, g.height)), (100.0, 130.0), "the wall's other end");
    assert_eq!(attachment(&objects(&s)[0]), Some((Plane::Ground, g.ground_offset)));
}

/// A grid with a value it can't be drawn without, or one out of range, isn't read, and neither are the
/// planes of the objects.
#[test]
fn a_grid_that_cannot_be_drawn_is_left_out() {
    let square = square(10.0, &ai::on_plane(0, 0.0));
    let level = ai::grid_point(100.0, 30.0);
    let far = ai::grid_point(5.0e6, 30.0);
    let changes: [(&str, &str); 10] = [
        ("Type", "4 /Int"),
        ("CellSize", "0 /Real"),
        ("CellSize", "-4 /Real"),
        ("LeftFaceAngle", "90 /Real"),
        ("LeftFaceAngle", "0 /Real"),
        ("StationPoint", &level),
        ("StationPoint", "100 /Real"),
        ("RightVanishingPoint", &far),
        ("LeftVanishingPoint", &ai::grid_point(150.0, 30.0)),
        // A third vanishing point is missing.
        ("Type", "3 /Int"),
    ];
    for change in changes {
        let s = opened(&ai::perspective_file(&with(ai::two_point_grid(), &[change]), &square));
        assert!(grid(&s).is_none(), "{change:?}");
        assert_eq!(attachment(&objects(&s)[0]), None, "{change:?}");
    }
    // Without its template box the file doesn't say where the page is on the canvas.
    let data = ai::perspective_file(&ai::two_point_grid(), &square).replacen("%AI3_TemplateBox: 100 50 100 50\n", "", 1);
    assert!(grid(&opened(&data)).is_none());
}

/// A plane moved behind the viewer stays in its first place, and an object there is on no plane;
/// the rest of the grid opens.
#[test]
fn a_plane_moved_behind_the_viewer_is_not_moved() {
    let entries = with(ai::two_point_grid(), &[("LeftPlaneBottomPoint", &ai::grid_point(-100.0, 80.0))]);
    let art = [square(10.0, &ai::on_plane(0, -200.0)), square(20.0, &ai::on_plane(1, 0.0))].concat();
    let s = opened(&ai::perspective_file(&entries, &art));
    let g = grid(&s).unwrap();
    g.validate().unwrap();
    assert_eq!(g.left_offset, 0.0);
    assert_eq!(objects(&s).iter().map(attachment).collect::<Vec<_>>(), [None, Some((Plane::Right, 0.0))]);
}

/// A group is on a plane when all it holds is on that plane at one depth. It is on it in place of its
/// objects, so releasing it leaves nothing on the grid; the objects of another group keep their planes.
#[test]
fn a_group_is_on_the_plane_its_objects_share() {
    let on = |x, plane, moved| square(x, &ai::on_plane(plane, moved));
    let art = [
        format!("u\n{}u\n{}{}U\nU\n", on(10.0, 1, 0.0), on(20.0, 1, 0.0), on(30.0, 1, 0.0)),
        format!("u\n{}{}U\n", on(40.0, 1, 0.0), on(50.0, 0, 0.0)),
        format!("u\n{}{}U\n", on(60.0, 1, 0.0), on(70.0, 1, 4.0)),
        format!("u\n{}{}U\n", on(80.0, 1, 0.0), square(90.0, "")),
    ]
    .concat();
    let mut s = opened(&ai::perspective_file(&ai::two_point_grid(), &art));
    let groups = objects(&s);
    assert_eq!(groups.iter().map(attachment).collect::<Vec<_>>(), [Some((Plane::Right, 0.0)), None, None, None]);
    let kids = |g: &Node| g.children().unwrap().iter().map(|n| attachment(n)).collect::<Vec<_>>();
    assert_eq!(kids(&groups[1]), [Some((Plane::Right, 0.0)), Some((Plane::Left, 0.0))]);
    assert_eq!(attached_roots(&s.doc().unwrap().doc).len(), 1 + 2 + 2 + 1);
    s.execute("perspective.release", &json!({"ids": [groups[0].id.0]})).unwrap();
    assert_eq!(attached_roots(&s.doc().unwrap().doc).len(), 2 + 2 + 1);
}

/// The file's grid leaves out what the document has a default for and gives offsets of 0: a command
/// that changes nothing still records no undo step, and one that changes the grid records one.
#[test]
fn a_command_that_changes_nothing_in_an_opened_file_records_no_undo_step() {
    for entries in [ai::two_point_grid(), one_point_grid()] {
        // On the right plane in both grids.
        let wall = if entries[0].1.starts_with('1') { 0 } else { 1 };
        let art = square(10.0, &ai::on_plane(wall, 0.0)) + &square(20.0, "");
        let mut s = opened(&ai::perspective_file(&entries, &art));
        let found = objects(&s);
        assert_eq!(found.iter().map(attachment).collect::<Vec<_>>(), [Some((Plane::Right, 0.0)), None]);
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        for (command, params) in [
            ("perspective.grid.set", json!({})),
            ("perspective.attach", json!({"ids": [found[0].id.0], "plane": "right"})),
            ("perspective.release", json!({"ids": [found[1].id.0]})),
        ] {
            s.execute(command, &params).unwrap();
            assert_eq!(steps(&s), before, "{command} in a {:?} grid", entries[0]);
        }
        s.execute("perspective.grid.set", &json!({"cell": 5})).unwrap();
        assert_eq!(steps(&s), before + 1);
    }
}

/// Art placed from a file as an editable copy, or pasted from a copied file, is on no plane: the
/// planes are those of the file's grid, which doesn't come along.
#[test]
fn art_placed_from_a_file_with_a_grid_is_on_no_plane() {
    let data = ai::perspective_file(&ai::two_point_grid(), &square(10.0, &ai::on_plane(1, 0.0)));
    let file = vectorcraft_format::base64_encode(&ai::ai(data.as_bytes(), "1 0 0 rg 10 50 5 5 re f"));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "grid.ai", "dataBase64": file})).unwrap();
    assert_eq!(attached_roots(&s.doc().unwrap().doc).len(), 1);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"name": "grid.ai", "dataBase64": file, "link": false})).unwrap();
    let placed = objects(&s);
    assert_eq!(placed.len(), 1);
    assert!(placed[0].geometric_bounds().is_some_and(|b| b.width() > 0.0), "{placed:?}");
    assert_eq!(attached_roots(&s.doc().unwrap().doc), []);
    s.execute("clipboard.importPdf", &json!({"dataBase64": file, "editingData": true})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(objects(&s).len(), 2);
    assert_eq!(attached_roots(&s.doc().unwrap().doc), []);
}

/// Type or a symbol on a plane is written twice, on `%_` lines and on plain ones, with its flat
/// original in a dictionary: it opens once, as its outlines, on its plane, with the name that
/// follows it. A group on `%_` lines that isn't such a copy stays.
#[test]
fn type_on_a_plane_opens_once() {
    let on = ai::on_plane(1, 0.0);
    let outlines = |p: &str, dict: &str| {
        let rect = ai::rect(10.0, 50.0, 15.0, 55.0).lines().map(|l| format!("{p}{l}\n")).collect::<String>();
        format!("{p}0 Ae\n{p}u\n{p}0 1 1 0 1 0 0 Xa\n{rect}{p}f\n{on}{p}U\n{dict}")
    };
    let original = "%_/ArtDictionary :\n%_1 /Int (ArtGridPlane) ,\n%_0 /Bool (PerspectivePluginGroup_EditingOriginalArt) ,\n%_X=\n%_u\n\
                    %_100 40 m\n%_100 45 L\n%_105 45 L\n%_f\n%_U\n%_X+\n%_ (PerspectivePluginGroup_OriginalArtGroupEntry) ,\n%_;\n%_\n";
    let end = "(Adobe Perspective Plugin Group) 1 0 0 XP\n"; // brand-ok: the plug-in's name in the files
    let type_on_plane = format!("{}{}{end}{}", outlines("%_", original), outlines("", ""), ai::named("Headline"));
    let s = opened(&ai::perspective_file(&ai::two_point_grid(), &type_on_plane));
    let found = objects(&s);
    let [one] = &found[..] else { panic!("one object: {found:?}") };
    assert!(matches!(&one.kind, NodeKind::Group { children, .. } if children.len() == 1), "{one:?}");
    assert_eq!((attachment(one), one.name.as_deref()), (Some((Plane::Right, 0.0)), Some("Headline")));

    let other = format!("{}{}{end}", outlines("%_", &on), outlines("", &on));
    assert_eq!(objects(&opened(&ai::perspective_file(&ai::two_point_grid(), &other))).len(), 2);
}

/// Beside a PDF part that draws the same art, the grid and the planes open too.
#[test]
fn the_grid_opens_beside_the_files_page() {
    let data = ai::perspective_file(&ai::two_point_grid(), &square(10.0, &ai::on_plane(1, 0.0)));
    let s = opened_beside(&data, "1 0 0 rg 10 50 5 5 re f");
    assert_eq!(grid(&s).map(|g| g.origin), Some([100.0, 80.0]));
    let found = objects(&s);
    assert_eq!(found.iter().map(attachment).collect::<Vec<_>>(), [Some((Plane::Right, 0.0))]);
}

/// A file whose layers can't be read opens from its page, with the grid where its layers would have it: a
/// `.ai`, one whose page is in units of 10 points, each also with its type as outlines, and an EPS.
#[test]
fn a_file_that_opens_from_its_page_has_the_grid_of_its_layers() {
    let data = |art: &str| ai::perspective_file(&ai::two_point_grid(), art).into_bytes();
    let (readable, unreadable) = (data(&square(10.0, "")), data("/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n"));
    let (page, units) = ("1 0 0 rg 10 50 5 5 re f", "/UserUnit 10");
    let typed = format!("{page} 0 g BT /F1 12 Tf 100 50 Td (Hi) Tj ET");
    let program = "1 0 0 setrgbcolor 10 50 5 5 rectfill\n";
    let files = [
        ("points.ai", 1.0, ai::ai(&readable, page), ai::ai(&unreadable, &typed)),
        ("units.ai", 10.0, ai::ai_with(&readable, page, units), ai::ai_with(&unreadable, &typed, units)),
        ("page.eps", 1.0, ai::eps(&readable, program), ai::eps(&unreadable, program)),
    ];
    for (name, scale, layered, paged) in files {
        for params in [json!({}), json!({"textAsDefault": "outlines", "textAsDefaultForAi": true})] {
            let grid_in = |file: &[u8], from_page: bool| {
                let (s, r) = opened_file(name, file, params.clone());
                assert_eq!(r["warnings"].to_string().contains("layers weren't read"), from_page, "{name} {params}: {r}");
                s.doc().unwrap().doc.unknown.get("perspectiveGrid").cloned().unwrap_or_default()
            };
            let (want, got) = (grid_in(&layered, false), grid_in(&paged, true));
            assert_eq!(want["kind"], 2, "{name}: the layers have the grid");
            near(want["horizon"].as_f64().unwrap(), 30.0 * scale, name);
            assert!(json_approx_eq(&got, &want, 1e-9), "{name} {params}: {got}, not {want}");
        }
    }
}

/// A file of several pages that opens from them has its grid only when the trim box is at one place in all of
/// them: the grid is the whole document's.
#[test]
fn a_file_that_opens_from_several_pages_has_a_grid_when_their_trim_boxes_are_at_one_place() {
    let board = |x: u32| {
        let right = x + 200;
        format!(
            "%_/Dictionary :\n%_{x} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n\
             %_{right} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n"
        )
    };
    let start = "%_/Document :\n%_/Dictionary :\n";
    let boards = format!("{start}%_/Array :\n{}{}%_; (ArtboardArray) ,\n", board(0), board(300));
    let data = ai::perspective_file(&ai::two_point_grid(), "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n").replacen(start, &boards, 1);
    let stream = format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len());
    let private = format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(2));
    // A page whose art box is as large as its trim box and `by` points to the right of it.
    let page = |by: f64, entries: &str| PdfPage {
        trim: Some([30.0, 30.0, 230.0, 130.0]),
        art: Some([30.0 + by, 30.0, 230.0 + by, 130.0]),
        entries: entries.into(),
        ..PdfPage::new(260.0, 160.0, "1 0 0 rg 60 70 5 5 re f")
    };
    let origin = |second: f64| {
        let file = pdf_with(&[page(10.0, &private), page(second, "")], &[&stream], None);
        let (s, r) = opened_file("pages.ai", &file, json!({"cropTo": "art"}));
        assert!(r["warnings"].to_string().contains("layers weren't read"), "{r}");
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
        grid(&s).map(|g| Point::new(g.origin[0], g.origin[1]))
    };
    near_point(origin(10.0), (90.0, 80.0), "the grid's origin, moved as the art");
    assert_eq!(origin(-10.0), None, "the grid would be 20 points off the art of the second page");
}
