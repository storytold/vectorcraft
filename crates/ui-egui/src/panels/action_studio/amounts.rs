//! What a recorded transform does, and by how much: the distances of a move, the angle of a rotation or a shear, the
//! percentages of a scale and the axis of a reflection, as the rows of the Action Studio panel and the Edit menu show
//! them.

use std::hash::{Hash as _, Hasher as _};

use craft::ui::runtime::env::{Env, UnitKind, Units};
use craft_geom::Vec2;
use serde_json::Value;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::canvas::rulers::unit_kind;

/// The commands whose `dx` and `dy` are a distance on the page, in points with y down, and 0 when left out.
const MOVES: [&str; 4] = ["object.move", "edit.duplicate", "path.moveAnchors", "artboard.move"];

/// The commands with the same `dx` and `dy` that do not run without both.
const MOVES_WITH_BOTH: [&str; 4] = ["text.reshapeArea", "text.reshapePath", "object.mesh.movePoints", "object.slice.move"];

/// The most decimals that an angle and a percentage show.
const DECIMALS: usize = 2;

/// A transform as its recorded params give it. Angles are in degrees, counter-clockwise on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    /// A move by a distance on the page, with y down.
    Move(Vec2),
    /// A rotation by an angle.
    Rotate(f64),
    /// A rotation by an angle with a scale by one factor.
    RotateAndScale(f64, f64),
    /// A scale by its horizontal and vertical factors.
    Scale([f64; 2]),
    /// A scale by its factors along two perpendicular axes that may be turned on the page, as a turned bounding box's
    /// are. The factor along the axis nearer to horizontal comes first.
    ScaleOnBox([f64; 2]),
    /// A reflection across an axis at an angle from 0 up to 180, `None` for one that also scales or shears.
    Reflect(Option<f64>),
    /// A shear by an angle, `None` for one that also scales.
    Shear(Option<f64>),
}

fn close(x: f64, y: f64) -> bool {
    (x - y).abs() < 1e-9
}

/// The angle from 0 up to 180 of the line that `degrees` gives.
fn line_angle(degrees: f64) -> f64 {
    let angle = degrees.rem_euclid(180.0);
    if close(angle, 180.0) { 0.0 } else { angle }
}

impl Change {
    /// The change an `object.transform` matrix makes, `None` for a combined matrix that no kind names.
    pub(super) fn of_matrix(params: &Value) -> Option<Change> {
        let [a, b, c, d, e, f] = vectorcraft_engine::cmd::matrix_param(params, "matrix")?.as_coeffs();
        let square = close(b, 0.0) && close(c, 0.0);
        if square && close(a, 1.0) && close(d, 1.0) {
            return Some(Change::Move(Vec2::new(e, f)));
        }
        if a * d - b * c < 0.0 {
            let mirror = close(a, -d) && close(b, c) && close(a * a + b * b, 1.0);
            // The page's y is down, so its counter-clockwise angles are the matrix's negated.
            return Some(Change::Reflect(mirror.then(|| line_angle(-b.atan2(a).to_degrees() / 2.0))));
        }
        // A positive factor without a turn is a scale, and a negative one is a half turn.
        if close(a, d) && close(b, -c) && !(square && a >= 0.0) {
            let angle = craft_geom::normalize_deg(-b.atan2(a).to_degrees());
            let factor = a.hypot(b);
            return Some(if close(factor, 1.0) { Change::Rotate(angle) } else { Change::RotateAndScale(angle, factor) });
        }
        if square {
            return Some(Change::Scale([a, d]));
        }
        if close(b, c) {
            // A symmetric matrix scales along two perpendicular axes: the greater factor along one at `turn`.
            let (middle, reach) = ((a + d) / 2.0, ((a - d) / 2.0).hypot(b));
            let turn = (2.0 * b).atan2(a - d) / 2.0;
            let factors = [middle + reach, middle - reach];
            let level = turn.abs() <= std::f64::consts::FRAC_PI_4;
            return Some(Change::ScaleOnBox(if level { factors } else { [factors[1], factors[0]] }));
        }
        // A shear along any axis keeps the area and the sum of the diagonal, and its slant is what the matrix is short
        // of being symmetric.
        if close(a + d, 2.0) && close(a * d - b * c, 1.0) {
            return Some(Change::Shear(Some((b - c).atan().to_degrees())));
        }
        (close(b, 0.0) || close(c, 0.0)).then_some(Change::Shear(None))
    }

    /// Returns the change that playing `command` with its recorded `params` makes, if they describe an amount that the
    /// command takes. The other params, such as `copy`, are not checked. A null is an omitted value, as when a recorded
    /// step is played.
    fn of(command: &str, params: &Value, session: &Session) -> Option<Change> {
        vectorcraft_engine::cmd::reading_saved_step(true, || Change::of_step(command, params, session))
    }

    fn of_step(command: &str, params: &Value, session: &Session) -> Option<Change> {
        let given = |key: &str| params.get(key).filter(|value| !value.is_null());
        let number = |key: &str, default: f64| given(key).map_or(Some(default), Value::as_f64);
        // Whether a scale or a reflection acts along the bounding box; `None` for a basis the commands refuse.
        let on_box = || match given("basis").map(Value::as_str) {
            None | Some(Some("page")) => Some(false),
            Some(Some("box")) => Some(true),
            Some(_) => None,
        };
        match command {
            "object.transform" => Change::of_matrix(params),
            // An entry does not say what it moved. This is the distance of art, which differs from that of ruler guides
            // while Constrain Angle is set.
            "object.nudge" => vectorcraft_engine::cmd::nudge_distance(session, params).ok().map(|(art, _)| Change::Move(art)),
            "path.moveHandles" => vectorcraft_engine::cmd::handle_move_distance(params).ok().map(Change::Move),
            "object.rotate" if given("absolute").is_none_or(|absolute| absolute == false) => number("angle", 0.0).map(Change::Rotate),
            "object.scale" => {
                let sx = params.get("sx")?.as_f64()?;
                let (sx, sy) = vectorcraft_engine::cmd::scale_factors(sx, number("sy", sx)?).ok()?;
                let factors = [sx, sy];
                Some(if on_box()? { Change::ScaleOnBox(factors) } else { Change::Scale(factors) })
            }
            "object.reflect" => {
                on_box()?;
                let axis = params.get("axis");
                vectorcraft_engine::cmd::reflect_axis(axis).ok()?;
                Some(Change::Reflect(Some(match axis {
                    Some(Value::String(axis)) if axis == "horizontal" => 0.0,
                    Some(Value::Number(axis)) => line_angle(axis.as_f64()?),
                    _ => 90.0,
                })))
            }
            // The slant that is applied: 120° leans as -60° does.
            "object.shear" => {
                let slant = vectorcraft_engine::cmd::shear_tangent(number("angle", 0.0)?).ok()?;
                vectorcraft_engine::cmd::shear_matrix(params.get("axis"), slant).ok()?;
                Some(Change::Shear(Some(slant.atan().to_degrees())))
            }
            _ if MOVES.contains(&command) => Some(Change::Move(Vec2::new(number("dx", 0.0)?, number("dy", 0.0)?))),
            _ if MOVES_WITH_BOTH.contains(&command) => Some(Change::Move(Vec2::new(given("dx")?.as_f64()?, given("dy")?.as_f64()?))),
            _ => None,
        }
    }

    /// The change's name in the interface language.
    pub(super) fn label(self) -> &'static str {
        match self {
            Change::Move(_) => tl!("Move"),
            Change::Rotate(_) => tl!("Rotate"),
            Change::RotateAndScale(..) => tl!("Rotate & Scale"),
            Change::Scale(_) | Change::ScaleOnBox(_) => tl!("Scale"),
            Change::Reflect(_) => tl!("Reflect"),
            Change::Shear(_) => tl!("Shear"),
        }
    }
}

/// `n` rounded to `decimals`, and 0 for a negative number that rounds to it.
fn rounded(n: f64, decimals: usize) -> f64 {
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
    (n * scale).round() / scale + 0.0
}

/// What the amounts are written with: the General unit, the number format and unit words of the interface, and the
/// session, whose settings give the arrow keys' step.
pub(super) struct Amounts<'a> {
    units: Units,
    unit: Unit,
    session: &'a Session,
}

impl<'a> Amounts<'a> {
    /// The amounts of `app`'s active document, `None` before the app has a window.
    pub(super) fn new(app: &'a VectorcraftApp) -> Option<Self> {
        let units = Env::of_root(app.ui_ctx.as_ref()?).units();
        Some(Amounts { units, unit: app.session.general_unit(), session: &app.session })
    }

    /// Returns how much `command` changes with `params`.
    /// Returns `None` for a command without an amount or a move that rounds to zero on both axes in the unit shown.
    pub(super) fn text(&self, command: &str, params: &Value) -> Option<String> {
        match Change::of(command, params, self.session)? {
            Change::Move(by) => {
                let axes: Vec<String> = [(tl!("X"), by.x), (tl!("Y"), by.y)].into_iter().filter_map(|(axis, by)| self.distance(axis, by)).collect();
                (!axes.is_empty()).then(|| axes.join(", "))
            }
            Change::Rotate(angle) | Change::Shear(Some(angle)) => Some(self.degrees(angle)),
            Change::RotateAndScale(angle, factor) => Some(format!("{}, {}", self.degrees(angle), self.percent(factor))),
            change @ (Change::Scale(factors) | Change::ScaleOnBox(factors)) => {
                let [across, down] = factors.map(|factor| self.percent(factor));
                Some(match change {
                    _ if across == down => across,
                    Change::Scale(_) => format!("{} {across}, {} {down}", tl!("X"), tl!("Y")),
                    _ => format!("{across}, {down}"),
                })
            }
            Change::Reflect(Some(0.0)) => Some(tl!("Horizontal").to_string()),
            Change::Reflect(Some(axis)) if close(axis, 90.0) => Some(tl!("Vertical").to_string()),
            Change::Reflect(Some(axis)) => Some(self.degrees(axis)),
            Change::Reflect(None) | Change::Shear(None) => None,
        }
    }

    /// A move by `points` along `axis` with its sign, rounded as the Transform panel's fields are; `None` for one that
    /// rounds to 0.
    fn distance(&self, axis: &str, points: f64) -> Option<String> {
        let decimals = self.unit.decimals();
        let n = rounded(self.unit.from_pt(points), decimals);
        let text = self.units.text(unit_kind(self.unit), n, 0..=decimals);
        (n != 0.0).then(|| format!("{axis} {}{text}", if n > 0.0 { "+" } else { "" }))
    }

    fn degrees(&self, angle: f64) -> String {
        self.units.text(UnitKind::Degrees, rounded(angle, DECIMALS), 0..=DECIMALS)
    }

    fn percent(&self, factor: f64) -> String {
        self.units.text(UnitKind::Percent, rounded(factor * 100.0, DECIMALS), 0..=DECIMALS)
    }
}

/// What the amounts of the active document's list depend on besides the list, for the keys that decide when menus are
/// made again: the unit, the number format, and the settings that give the arrow keys' step. 0 while the list has no
/// entry or the app has no window.
pub(crate) fn key(app: &VectorcraftApp) -> u64 {
    let listed = app.session.active().is_some_and(|st| st.action_studio.entry_count() > 0);
    let Some(amounts) = Amounts::new(app).filter(|_| listed) else { return 0 };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    amounts.units.text(unit_kind(amounts.unit), -0.5, 1..=1).hash(&mut h);
    (amounts.unit.key(), amounts.session.keyboard_increment().to_bits(), amounts.session.prefs.constrain_angle.to_bits()).hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// An app with a document in `unit` and a window whose numbers are English.
    fn app_in(unit: &str) -> VectorcraftApp {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let ctx = crate::testing::window_context();
        let mut app = crate::testing::windowed_in(VectorcraftApp::new(Session::new(), Default::default()), &ctx);
        crate::testing::set_number_region(&mut app, &ctx, "en-US");
        app.run("file.new", json!({ "width": 200, "height": 200 })).unwrap();
        app.run("document.setUnits", json!({ "units": unit })).unwrap();
        app
    }

    fn text(app: &VectorcraftApp, command: &str, params: &Value) -> Option<String> {
        Amounts::new(app).expect("the window").text(command, params)
    }

    #[test]
    fn a_move_names_the_axes_it_moves_on_in_the_documents_unit() {
        let app = app_in("mm");
        let mm = Unit::Millimeters.points();
        let moved = |dx: f64, dy: f64| text(&app, "object.move", &json!({ "dx": dx * mm, "dy": dy * mm }));
        assert_eq!(moved(-10.0, 0.0).as_deref(), Some("X -10 mm"));
        assert_eq!(moved(0.0, 2.5).as_deref(), Some("Y +2.5 mm"), "down is positive, as in the Transform panel");
        assert_eq!(moved(-1500.2, 234_444.0).as_deref(), Some("X -1500.2 mm, Y +234444 mm"));
        assert_eq!(moved(1e-7, -1e-7), None, "a move that rounds to 0 on both axes");
        let drag = json!({ "matrix": [1.0, 0.0, 0.0, 1.0, -10.0 * mm, 0.0], "copy": true });
        assert_eq!(text(&app, "object.transform", &drag).as_deref(), Some("X -10 mm"), "a drag that copies");
        assert_eq!(text(&app, "path.moveAnchors", &json!({ "dx": mm })).as_deref(), Some("X +1 mm"));
        assert_eq!(text(&app_in("pt"), "object.move", &json!({ "dx": 72, "dy": 0 })).as_deref(), Some("X +72 pt"));
    }

    /// The step of an arrow key follows the preferences, as its playback does, and a recorded grid step does not.
    #[test]
    fn a_nudge_shows_the_distance_that_playing_it_moves() {
        let mut app = app_in("pt");
        app.session.prefs.keyboard_increment = 3.0;
        let up = json!({ "dx": 0, "dy": -1, "big": true });
        assert_eq!(text(&app, "object.nudge", &up).as_deref(), Some("Y -30 pt"));
        app.session.prefs.constrain_angle = 90.0;
        assert_eq!(text(&app, "object.nudge", &json!({ "dx": 1, "dy": 0 })).as_deref(), Some("Y -3 pt"), "right turned a quarter turn");
        assert_eq!(text(&app, "object.nudge", &json!({ "dx": 1, "dy": 0, "gridDelta": [4.5, 0] })).as_deref(), Some("X +4.5 pt"));
        app.session.prefs.constrain_angle = 0.0;
        let nulls = json!({ "dx": 1, "dy": null, "big": null, "fine": null, "gridDelta": null });
        assert_eq!(text(&app, "object.nudge", &nulls).as_deref(), Some("X +3 pt"), "a null is an omitted value");
        app.session.keyboard_increment_override = Some(5.0);
        assert_eq!(text(&app, "object.nudge", &nulls).as_deref(), Some("X +5 pt"), "the workspace's increment");
    }

    #[test]
    fn a_command_and_the_matrix_it_applies_show_the_same_amount() {
        let app = app_in("pt");
        assert_eq!(text(&app, "object.rotate", &json!({})).as_deref(), Some("0°"));
        assert_eq!(text(&app, "object.shear", &json!({})).as_deref(), Some("0°"));
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let slant = 20f64.to_radians().tan();
        for (command, params, matrix, shown) in [
            ("object.rotate", json!({ "angle": 45 }), [half, -half, half, half], "45°"),
            ("object.rotate", json!({ "angle": 180 }), [-1.0, 0.0, 0.0, -1.0], "180°"),
            ("object.scale", json!({ "sx": 150 }), [1.5, 0.0, 0.0, 1.5], "150%"),
            ("object.scale", json!({ "sx": 150, "sy": 33.3333 }), [1.5, 0.0, 0.0, 0.333_333], "X 150%, Y 33.33%"),
            ("object.reflect", json!({}), [-1.0, 0.0, 0.0, 1.0], "Vertical"),
            ("object.reflect", json!({ "axis": "horizontal" }), [1.0, 0.0, 0.0, -1.0], "Horizontal"),
            ("object.reflect", json!({ "axis": 45 }), [0.0, -1.0, -1.0, 0.0], "45°"),
            ("object.shear", json!({ "angle": 20 }), [1.0, 0.0, -slant, 1.0], "20°"),
            ("object.shear", json!({ "angle": -160 }), [1.0, 0.0, -slant, 1.0], "20°"),
            ("object.shear", json!({ "angle": 20, "axis": "vertical" }), [1.0, slant, 0.0, 1.0], "20°"),
            ("object.shear", json!({ "angle": 20, "axis": 0 }), [1.0, 0.0, -slant, 1.0], "20°"),
            ("object.shear", json!({ "angle": 20, "axis": null }), [1.0, 0.0, -slant, 1.0], "20°"),
        ] {
            let [a, b, c, d] = matrix;
            assert_eq!(text(&app, command, &params).as_deref(), Some(shown), "{command} {params}");
            assert_eq!(text(&app, "object.transform", &json!({ "matrix": [a, b, c, d, 7, 9] })).as_deref(), Some(shown), "{command} {matrix:?}");
        }
        let turned = json!({ "matrix": [0, 2, -2, 0, 0, 0] });
        assert_eq!(text(&app, "object.transform", &turned).as_deref(), Some("-90°, 200%"));
        assert_eq!(text(&app, "object.reflect", &json!({ "axis": -1e-12 })).as_deref(), Some("Horizontal"));
    }

    /// The drags of a turned bounding box's handles scale and shear along its axes, which the page's do not share.
    #[test]
    fn a_drag_along_a_turned_box_shows_the_amount_it_has_on_the_box() {
        let app = app_in("pt");
        let on_box = |turn: f64, [a, b, c, d]: [f64; 4]| {
            let turn = craft_geom::rotate_deg(turn);
            let [a, b, c, d, _, _] = (turn * craft_geom::Affine::new([a, b, c, d, 0.0, 0.0]) * turn.inverse()).as_coeffs();
            text(&app, "object.transform", &json!({ "matrix": [a, b, c, d, 7, 9] }))
        };
        assert_eq!(on_box(30.0, [2.0, 0.0, 0.0, 0.5]).as_deref(), Some("200%, 50%"));
        assert_eq!(on_box(-30.0, [0.5, 0.0, 0.0, 2.0]).as_deref(), Some("50%, 200%"));
        assert_eq!(on_box(30.0, [1.0, 0.0, -20f64.to_radians().tan(), 1.0]).as_deref(), Some("20°"));
        assert_eq!(text(&app, "object.scale", &json!({ "sx": 200, "sy": 50, "basis": "box" })).as_deref(), Some("200%, 50%"));
    }

    #[test]
    fn move_commands_show_both_axes_and_an_omitted_one_only_where_it_is_optional() {
        let app = app_in("pt");
        for (command, optional) in [
            ("object.move", true),
            ("edit.duplicate", true),
            ("path.moveAnchors", true),
            ("artboard.move", true),
            ("path.moveHandles", false),
            ("text.reshapeArea", false),
            ("text.reshapePath", false),
            ("object.mesh.movePoints", false),
            ("object.slice.move", false),
        ] {
            assert_eq!(text(&app, command, &json!({ "dx": 3, "dy": -2 })).as_deref(), Some("X +3 pt, Y -2 pt"), "{command}");
            for params in [json!({ "dx": 3 }), json!({ "dx": 3, "dy": null })] {
                assert_eq!(text(&app, command, &params).as_deref(), optional.then_some("X +3 pt"), "{command} {params}");
            }
        }
    }

    #[test]
    fn params_without_an_amount_show_none() {
        let app = app_in("pt");
        for (command, params) in [
            ("object.rotate", json!({ "angle": 30, "absolute": true })),
            ("object.transformAgain", json!({})),
            ("object.transform", json!({ "matrix": [-2, 0, 0, 1, 0, 0] })),
            ("object.transform", json!({ "matrix": [2, 0, 1, 1, 0, 0] })),
            ("object.transform", json!({ "matrix": [1, 0, 0, 1, 72, null, 0] })),
            ("object.move", json!({ "dx": "3", "dy": 2 })),
            ("object.move", json!({ "dx": 3, "dy": "2" })),
            ("object.nudge", json!({ "dx": "1", "dy": 1 })),
            ("object.nudge", json!({ "dx": 1, "big": "true" })),
            ("path.moveHandles", json!({ "dx": 1e9, "dy": 0 })),
            ("path.moveHandles", json!({ "dx": 0, "dy": -2e9 })),
            ("path.moveHandles", json!({ "dx": "3", "dy": 2 })),
            ("object.scale", json!({ "sx": 150, "sy": "80" })),
            ("object.scale", json!({ "sx": 0 })),
            ("object.scale", json!({ "sx": 150, "sy": 0 })),
            ("object.rotate", json!({ "angle": "30" })),
            ("object.shear", json!({ "angle": "30" })),
            ("object.shear", json!({ "angle": 90 })),
            ("object.shear", json!({ "angle": 360 })),
            ("object.shear", json!({ "angle": 20, "axis": "diagonal" })),
            ("object.shear", json!({ "angle": 20, "axis": true })),
            ("object.shear", json!({ "angle": 20, "axis": 400 })),
            ("object.reflect", json!({ "axis": "diagonal" })),
            ("object.reflect", json!({ "basis": "art" })),
            ("object.scale", json!({ "sx": 150, "basis": "art" })),
            ("object.rotate", json!({ "angle": 30, "absolute": "true" })),
            ("edit.duplicate", json!({})),
            ("shape.rectangle", json!({ "x": 20, "y": 20 })),
        ] {
            assert_eq!(text(&app, command, &params), None, "{command} {params}");
        }
    }

    #[test]
    fn a_half_turn_is_a_rotation_and_not_a_scale() {
        let kind = |a: f64, d: f64| Change::of_matrix(&json!({ "matrix": [a, 0, 0, d, 0, 0] })).map(Change::label);
        assert_eq!([kind(-1.0, -1.0), kind(-2.0, -2.0), kind(-2.0, -3.0)], [Some("Rotate"), Some("Rotate & Scale"), Some("Scale")]);
    }
}
