use craft::ui::runtime::keys;
use egui::{Event, Key};

use super::{VectorcraftApp, json};

/// Does this Escape reset the view's rotation? The caller has checked that nothing earlier took
/// the press. It does when the view is rotated and no pointer button is held or let go in this
/// frame (a tab or panel drag takes the Escape, in its release frame too).
pub(super) fn escape_resets_rotation(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    app.view().is_some_and(|v| v.rotation != 0.0) && !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
}

/// The state an Escape press left: the document, the tool and the view's angle after the press. With a tool other than
/// Rotate View, the next Escape can reset a rotated view while all three are the same and no other input or loss of
/// window focus came between.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RotationEscape {
    doc: u64,
    tool: &'static str,
    rotation: f64,
}

/// The [`RotationEscape`] for the state now, or `None` without a document or view.
pub(super) fn rotation_escape(app: &VectorcraftApp) -> Option<RotationEscape> {
    let doc = app.session.active()?.uid;
    let rotation = app.view()?.rotation;
    Some(RotationEscape { doc, tool: app.session.tool_id(), rotation })
}

/// How one pass's input counts toward the two Escape presses in a row that reset a rotated view ([`take_rotation_escape`]).
pub(super) struct EscapePass {
    /// The state the Escape press before the pass's first one left, when no other input came between them; `None`
    /// for a pass without an Escape press.
    pub(super) first: Option<RotationEscape>,
    /// No other input came after the pass's last Escape press, so the state after the pass is the first of a pair.
    pub(super) arm: bool,
}

/// Reads this pass's key and pointer events in the order they arrived, whichever component took them. The runtime
/// identifies the Escape presses it routes, including the one that cancels a captured pointer press. A pass handles
/// one Escape, so its presses count as one. Another key press, a pointer button press or a pass in which the window
/// loses focus starts the count again, as does text or a clipboard event without a key press. Held Escape repeats
/// leave the count alone.
pub(super) fn take_rotation_escape(app: &mut VectorcraftApp, ctx: &egui::Context) -> EscapePass {
    let escape_places = keys::escape_places(ctx);
    let events = keys::pass_events(ctx);
    let key_pressed = events.iter().any(|(_, event)| matches!(event, Event::Key { pressed: true, .. }));
    // Input without a place among the key and pointer events: text or a clipboard event without a key press (a host's
    // paste can arrive that way), or the window losing focus.
    let unplaced = (!key_pressed && keys::keyed(ctx)) || ctx.input(|i| i.events.iter().any(|event| matches!(event, Event::WindowFocused(false))));
    let current = rotation_escape(app);
    let mut first = app.ui.rotation_escape.take().filter(|first| !unplaced && current.as_ref() == Some(first));
    // Whether Escape was down before this pass: the platform can report the repeats of a held key as fresh presses.
    let down_id = egui::Id::unique(("rotation-escape-down", ctx.viewport_id()));
    let mut escape_down = ctx.data(|data| data.get_temp::<bool>(down_id)).unwrap_or(false);
    let (mut pressed, mut arm) = (false, false);
    for (place, event) in events {
        let interrupts = match event {
            Event::Key { key: Key::Escape, pressed: down, repeat, .. } => {
                let was_down = std::mem::replace(&mut escape_down, down);
                if down && escape_places.contains(&place) {
                    pressed = true;
                    arm = !unplaced;
                    false
                } else {
                    // A fresh press the runtime did not route as Escape ran a shortcut.
                    down && !was_down && !repeat
                }
            }
            Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. } => true,
            _ => false,
        };
        if interrupts {
            if !pressed {
                first = None;
            }
            arm = false;
        }
    }
    let down = keys::key_down(ctx, craft::keymap::Key::Escape);
    ctx.data_mut(|data| data.insert_temp(down_id, down));
    if !pressed {
        app.ui.rotation_escape = first;
        return EscapePass { first: None, arm: false };
    }
    EscapePass { first, arm }
}

/// Go to the next artboard (`next`) or the previous one with `view.goToArtboard`, as the status bar
/// navigator's Next and Previous buttons do, for the arrow keys and a click in Presentation Mode.
/// On the last artboard a step forward leaves the view as it is, and so does a step back on the
/// first.
pub(crate) fn presentation_step(app: &mut VectorcraftApp, next: bool) {
    let n = app.session.active().map_or(0, |d| d.doc.artboards.len());
    let at = crate::panels::artboards::selected(app, n);
    let to = if next { (at + 1 < n).then_some("next") } else { (at > 0).then_some("previous") };
    if let Some(to) = to
        && let Err(e) = app.run("view.goToArtboard", json!({ "index": to }))
    {
        app.status(e);
    }
}
