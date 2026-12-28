/// `f` over the open hosted dialog, with the window's context; `None` when none is open.
fn with_dialog<R>(app: &VectorcraftApp, f: impl FnOnce(&mut HostedParamDialog, &egui::Context) -> R) -> Option<R> {
    let ctx = app.ui_ctx().clone()?;
    app.dialogs()?.with(|host| host.get_mut::<HostedParamDialog>().map(|d| f(d, &ctx)))
}

/// Sets the open hosted dialog's field `name`, as typing in it does.
pub(crate) fn set_dialog_field(app: &mut VectorcraftApp, name: &str, value: Value) {
    let set = with_dialog(app, |d, ctx| d.set_json_field(ctx, name, value));
    assert_eq!(set, Some(Ok(())), "{name}");
}

/// OK in the open hosted dialog; the app's dialog pass runs what it answered.
pub(crate) fn confirm_dialog(app: &mut VectorcraftApp) {
    close_dialog(app, true);
}

/// Cancel in the open hosted dialog.
pub(crate) fn cancel_dialog(app: &mut VectorcraftApp) {
    close_dialog(app, false);
}

fn close_dialog(app: &mut VectorcraftApp, ok: bool) {
    let (Some(ctx), Some(dialogs)) = (app.ui_ctx().clone(), app.dialogs()) else { panic!("no window") };
    dialogs.with(|host| {
        let id = host.get::<HostedParamDialog>().map(StackDialog::id).expect("a hosted dialog is open");
        if ok { host.confirm_by_id(&ctx, id) } else { host.cancel_by_id(&ctx, id) }
    });
    crate::dialogs::host::pump(app, &ctx);
}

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
