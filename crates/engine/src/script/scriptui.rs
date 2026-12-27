//! The host functions of ScriptUI palettes, which the session keeps after the run. The rest of
//! ScriptUI is in [`vectorcraft_script::scriptui`].

use std::rc::Rc;

use vectorcraft_js::{Data, HostError, HostItem, Realm, RunError};
pub use vectorcraft_script::scriptui::*;

use super::Host;

/// The host function `f` of a palette, for the run `link` holds.
fn function(link: &super::Link, f: fn(&Host, &[Data]) -> Result<Data, HostError>) -> HostItem {
    let l = link.clone();
    HostItem::Function(Rc::new(move |a| f(&*super::current(&l)?, &a)))
}

/// Adds `Window` to the realm, for the run `link` holds.
pub(super) fn add_window(realm: &mut Realm, link: &super::Link) -> Result<(), RunError> {
    let kept = vec![
        ("paletteShow".into(), function(link, palette_show)),
        ("paletteUpdate".into(), function(link, palette_update)),
        ("paletteHide".into(), function(link, palette_hide)),
        ("paletteClose".into(), function(link, palette_close)),
        ("paletteTake".into(), function(link, palette_take)),
        ("palettePending".into(), function(link, palette_pending)),
    ];
    install(realm, &link.run, kept)
}

/// A palette's `show()`, with its description and its id (none the first time). → its id.
fn palette_show(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    let dialog = described(host, args)?;
    let id = palette_id(args.get(1));
    let grants = host.disk.borrow().own().to_string();
    let errors = dialog.draw_errors();
    let id =
        host.session.borrow_mut().script_palettes.show(id, &engine, (host.file.clone(), grants, &host.actions), dialog).map_err(HostError::Range)?;
    report_palette_draw_errors(host, id, &engine, errors);
    Ok(Data::Number(id as f64))
}

/// The palette `id`'s controls as a handler, `add()` or `update()` left them.
fn palette_update(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if matches!(args.get(2), Some(Data::Bool(true))) {
        host.charge_call(args.iter().map(super::data_size).sum())?;
        if let (Some(description), Some(id)) = (args.first(), palette_id(args.get(1))) {
            report_palette_draw_errors(host, id, &engine, palette_description_errors(description));
        }
        return Ok(Data::Undefined);
    }
    let dialog = described(host, args)?;
    if let Some(id) = palette_id(args.get(1)) {
        let errors = dialog.draw_errors();
        if host.session.borrow_mut().script_palettes.update(id, &engine, dialog) {
            report_palette_draw_errors(host, id, &engine, errors);
        }
    }
    Ok(Data::Undefined)
}

fn report_palette_draw_errors(host: &Host, id: u64, engine: &str, errors: Vec<String>) {
    let new = host.session.borrow_mut().script_palettes.draw_errors(id, engine, errors);
    for e in new {
        host.write(&e, true);
    }
}

/// A palette's `update()` takes the oldest event the person gave a palette of the run's engine,
/// which no run has handled yet, as `paletteEvent` gives it; `null` when none waits. Until the next
/// `palettePending`, `app.doScript` plays the actions of the run that showed the event's palette.
fn palette_take(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    let taken = host.session.borrow_mut().script_palettes.take_for(&engine);
    let (data, actions) = match taken {
        Some((queued, actions)) => (event_data(queued), Some(actions)),
        None => (Data::Null, None),
    };
    *host.palette_actions.borrow_mut() = actions;
    Ok(data)
}

/// Whether an event waits for a palette of the run's engine, which a palette's `update()` asks
/// before it gives the palettes' controls and takes the event with `paletteTake`, and once more
/// after the event's handlers end. `app.doScript` then plays the run's own actions again.
fn palette_pending(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    *host.palette_actions.borrow_mut() = None;
    let engine = palette_engine(host)?.to_string();
    Ok(Data::Bool(host.session.borrow().script_palettes.waits_for(&engine)))
}

fn palette_hide(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if let Some(id) = palette_id(args.first()) {
        host.session.borrow_mut().script_palettes.hide(id, &engine);
    }
    Ok(Data::Undefined)
}

fn palette_close(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if let Some(id) = palette_id(args.first()) {
        host.session.borrow_mut().script_palettes.close(id, &engine);
    }
    Ok(Data::Undefined)
}
