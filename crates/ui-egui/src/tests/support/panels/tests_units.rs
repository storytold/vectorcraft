/// Whether a length field's `value` reads `pt` points in `unit`, to the decimals it shows: a length field's value is
/// its number and the unit's suffix painted after it, as [`Unit::format`] writes them.
pub(crate) fn reads(value: Option<String>, unit: Unit, pt: f64) -> bool {
    value.is_some_and(|v| {
        let Some(number) = v.strip_suffix(unit.suffix()).map(str::trim_end) else { return false };
        let number = vectorcraft_doc::decimal_point(number);
        let decimals = number.split_once('.').map_or(0, |(_, d)| d.len());
        number.parse::<f64>().is_ok_and(|shown| (shown - unit.from_pt(pt)).abs() <= 0.5 * 10f64.powi(-(decimals as i32)) + 1e-9)
    })
}

fn general_mm(app: &mut VectorcraftApp) {
    app.run("prefs.set", json!({"key": "unitsGeneral", "value": "Millimeters"})).unwrap();
}
