use vectorcraft_doc::Node;
use vectorcraft_three_d::fold::kept_angle;

/// Object data key: a fold line's own fold angle, in degrees. Native save keeps it; SVG export
/// leaves `vc-` keys out.
pub const KEY: &str = "vc-fold-angle";

/// The range a fold angle may take, in degrees.
pub const RANGE: std::ops::RangeInclusive<f64> = -180.0..=180.0;

/// `angle` to the millionth of a degree, when it is a finite number from -180 to 180.
pub fn in_range(angle: f64) -> Option<f64> {
    (angle.is_finite() && RANGE.contains(&angle)).then(|| kept_angle(angle))
}

/// Writes `angle` (`None`: takes it away) into `n`'s data under [`KEY`].
pub fn write(n: &mut Node, angle: Option<f64>) {
    // `+ 0.0` turns -0 into 0, so a line set to 0° reads "0".
    let text = angle.map(|a| format!("{}", a + 0.0));
    n.edit_attrs(|a| match text {
        Some(text) => match a.data.iter_mut().find(|(k, _)| k == KEY) {
            Some(e) => e.1 = text,
            None => a.data.push((KEY.into(), text)),
        },
        None => a.data.retain(|(k, _)| k != KEY),
    });
}

/// Gives `n`, a mark or line a graph draws, the fold angle the graph keeps for it. A number from a file that is not an
/// angle from -180 to 180 is left out.
pub(crate) fn draw(n: &mut Node, angle: f64) {
    if let Some(angle) = in_range(angle) {
        write(n, Some(angle));
    }
}
