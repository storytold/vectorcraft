//! The message of a number field that set a typed value to the nearest limit of its range: its text, and where a dialog
//! keeps it. A panel shows the message in the status bar. A dialog shows it under the field until the field gets another
//! value, and keeps OK waiting until the key or the click that left the field has ended.

use std::fmt::Debug;
use std::hash::Hash;

use craft::theme::variant::Tone;
use craft::ui::contract::Show as _;
use craft::ui::form::{Field, Help};
use craft::ui::runtime::access::{Politeness, announce};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::{measure, pointer};
use craft::ui::text::{RangeAlert, TextWords};
use egui::{Context, Id, Ui};

/// A limit from this size on is no limit for the user, and the message leaves it out.
const NO_LIMIT: f64 = 1e300;

/// Formats the range and units for a clamped entry using the dialog's range messages. A range without an upper limit
/// has a message that names only the lower one. A range from the least positive number on takes every number above 0,
/// and its message says so.
pub fn range_message(alert: &RangeAlert, env: &Env) -> String {
    let words = env.words::<TextWords>();
    let units = env.units();
    // A field of a plain number can have an empty unit.
    let unit = alert.unit.as_ref().map(|unit| env.view().resolve(unit)).filter(|unit| !unit.as_str().is_empty());
    let end = |n| match (&unit, alert.unit_kind) {
        (Some(unit), _) => {
            let number = units.number(n, alert.decimals.clone());
            words.range_end.fill(&[("n", number.as_str()), ("unit", unit.as_str())])
        }
        (None, Some(kind)) => units.text(kind, n, alert.decimals.clone()),
        (None, None) => units.number(n, alert.decimals.clone()),
    };
    let (start, last) = (*alert.range.start(), *alert.range.end());
    let low = end(start);
    if last >= NO_LIMIT {
        return crate::i18n::fmt(tl!("A value of at least {low} is required. Closest value inserted."), &[("low", low.as_str())]);
    }
    let high = end(last);
    if start > 0.0 && start < f64::MIN_POSITIVE {
        let text = tl!("A value above {low} and up to {high} is required. Closest value inserted.");
        return crate::i18n::fmt(text, &[("low", end(0.0).as_str()), ("high", high.as_str())]);
    }
    let sentence = if alert.whole {
        &words.range_integer
    } else if unit.is_some() || alert.unit_kind.is_some() {
        &words.range_value
    } else {
        &words.range_number
    };
    sentence.fill(&[("low", &low), ("high", &high)])
}

/// Puts the message of `alert`, the `out_of_range` of a field's output, in `note`. Without an alert `note` stays as it is.
pub fn note_range(ui: &Ui, alert: Option<&RangeAlert>, note: &mut Option<String>) {
    if let Some(alert) = alert {
        *note = Some(range_message(alert, &Env::of(ui)));
    }
}

/// A range message a dialog shows, and the pass in which its field was set to the limit.
#[derive(Clone)]
pub struct RangeNote {
    message: String,
    since: u64,
}

/// The newer of two messages, for fields that share one line.
pub fn latest(one: Option<RangeNote>, other: Option<RangeNote>) -> Option<RangeNote> {
    [one, other].into_iter().flatten().max_by_key(|note| note.since)
}

/// The message a dialog keeps for one field.
#[derive(Clone)]
struct Kept {
    note: RangeNote,
    /// The value the field was set to.
    value: Option<f64>,
    /// The last pass that showed the field.
    pass: u64,
}

impl Kept {
    /// Whether the message still describes a field that holds `value` in pass `now`: the field was shown in this pass or
    /// the one before, and nothing else has changed its value. A value a dialog works out from others can differ from
    /// the kept one by rounding.
    fn holds(&self, value: Option<f64>, now: u64) -> bool {
        let same = match (self.value, value) {
            (Some(kept), Some(value)) => (kept - value).abs() <= 1e-12 * (1.0 + kept.abs()),
            (kept, value) => kept.is_none() && value.is_none(),
        };
        self.pass == now || (same && now.saturating_sub(self.pass) <= 1)
    }
}

/// Where the message of the field `key` is kept.
fn note_id(key: impl Hash + Debug) -> Id {
    Id::unique(("range-note", key))
}

/// The message kept in `id` for a field that holds `value`.
fn kept(ctx: &Context, id: Id, value: Option<f64>) -> Option<Kept> {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<Kept>(id)).filter(|kept| kept.holds(value, now))
}

/// The range message to show for the dialog field `key`, once the field is drawn. `value` is the value the field was
/// drawn with, `alert` the `out_of_range` of its output and `landed` the value its events left. The message is announced
/// when the alert comes, and stays until the field gets another value or is no longer drawn. `key` names one field among
/// those of all dialogs. A field whose units or limits can change while it is drawn has them in its key, so the message
/// of the old ones goes away.
pub fn range_note(ui: &Ui, key: impl Hash + Debug, value: Option<f64>, alert: Option<&RangeAlert>, landed: Option<f64>) -> Option<RangeNote> {
    let (ctx, id) = (ui.ctx(), note_id(key));
    let pass = ctx.cumulative_pass_nr();
    // A measuring run only lays the field out.
    if measure::active(ctx) {
        return kept(ctx, id, value).map(|kept| kept.note);
    }
    let next = match alert {
        Some(alert) => {
            let message = range_message(alert, &Env::of(ui));
            announce(ctx, message.clone(), Politeness::Polite);
            let hold = Hold { pass, held: pressed(ctx) };
            ctx.data_mut(|data| data.insert_temp(hold_id(), hold));
            // [`range_help`] is read before the control is drawn, so it has the message in the next pass.
            ctx.request_repaint();
            Some(Kept { note: RangeNote { message, since: pass }, value: landed.or(value), pass })
        }
        None if landed.is_some() => None,
        None => kept(ctx, id, value).map(|kept| Kept { pass, ..kept }),
    };
    let note = next.as_ref().map(|next| next.note.clone());
    ctx.data_mut(|data| {
        if let Some(next) = next {
            data.insert_temp(id, next);
        } else {
            data.remove::<Kept>(id);
        }
    });
    note
}

/// The edit that set a field to its limit, kept until the pointer press that left the field has ended: a click on OK
/// leaves the field at its press and picks OK at its release.
#[derive(Clone, Copy)]
struct Hold {
    /// The pass that made the hold, or the last one that read it.
    pass: u64,
    /// Whether a button was down in that pass.
    held: bool,
}

fn hold_id() -> Id {
    Id::unique("range-note-hold")
}

fn pressed(ctx: &Context) -> bool {
    !pointer::held_in_any_window(ctx).is_empty()
}

/// Whether OK and Enter wait in this pass, because the same key or click set a field of [`range_note`] to its limit. The
/// dialog then stays open with the message. A dialog reads this in every pass, after its fields.
pub fn holds_ok(ui: &Ui) -> bool {
    let (ctx, id) = (ui.ctx(), hold_id());
    let pass = ctx.cumulative_pass_nr();
    let Some(hold) = ctx.data(|data| data.get_temp::<Hold>(id)) else { return false };
    let holds = hold.pass == pass || (hold.held && pass.saturating_sub(hold.pass) <= 1);
    if !measure::active(ctx) && hold.pass != pass {
        let next = Hold { pass, held: pressed(ctx) };
        ctx.data_mut(|data| {
            if holds {
                data.insert_temp(id, next);
            } else {
                data.remove::<Hold>(id);
            }
        });
    }
    holds
}

/// Whether OK waited ([`holds_ok`]) in the pass that drew the dialog last. A button beside OK that confirms the dialog
/// through its host, such as Copy, waits in the same way: the host does not know that the rows hold OK.
pub fn held_ok(ctx: &Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<Hold>(hold_id())).is_some_and(|hold| pass.saturating_sub(hold.pass) <= 1)
}

/// The message that [`range_note`] keeps for the field `key`, which holds `value`.
pub fn range_help(ui: &Ui, key: impl Hash + Debug, value: Option<f64>) -> Option<RangeNote> {
    kept(ui.ctx(), note_id(key), value).map(|kept| kept.note)
}

/// `field` with `note` as the help line under its control, if there is one.
pub fn with_help(field: Field<'_>, note: Option<RangeNote>) -> Field<'_> {
    match note {
        Some(note) => field.help(help(note)),
        None => field,
    }
}

/// Shows `note` on a line of its own, for fields in a row or a grid that has no room for it.
pub fn range_line(ui: &mut Ui, note: Option<RangeNote>) {
    if let Some(note) = note {
        help(note).text().show(ui);
    }
}

fn help(note: RangeNote) -> Help {
    Help::Status(Tone::Warn, note.message.into())
}
