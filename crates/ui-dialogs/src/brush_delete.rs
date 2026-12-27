//! The Brushes panel's Delete Brush question ([`ask`]): Yes or No when none of the brushes is in
//! use, else Expand Strokes, Remove Strokes or Cancel. Yes and Remove Strokes run `brush.delete`,
//! which leaves the strokes that used the brushes as plain strokes; Expand Strokes runs it with
//! `expandStrokes`, which puts the brushes' art in place of those strokes.
//!
//! The question is a prompt on the window's dialog host; [`pump`] reads its answer each frame.

use craft::ui::dialog::{DialogResult, PromptChoice, StandardPrompt};
use serde_json::{Value, json};

use crate::VectorcraftApp;

/// The key of the Delete Brush question.
pub const KIND: &str = "brushDelete";

/// The Delete Brush prompt; `StandardPrompt` has one id and one result type for every custom prompt,
/// so each question is a type of its own.
pub struct BrushDeleteQuestion(pub StandardPrompt);

super::confirm::wrapped_dialog!(BrushDeleteQuestion, StandardPrompt, KIND);

/// What the question is about: the document it was asked in, the `brush.delete` params and whether a
/// stroke uses one of the brushes.
pub struct BrushDeleteAsk {
    doc: Option<(u64, u64)>,
    params: Value,
    /// Whether a stroke uses one of the brushes.
    pub used: bool,
}

/// Ask whether to delete the brushes `params` names (`used`: one of them is in use).
pub fn ask(app: &mut VectorcraftApp, params: Value, used: bool) {
    let Some(dialogs) = app.dialogs() else {
        app.status("no window");
        return;
    };
    let (message, yes, no) = words(used);
    let doc = app.session().active().map(|d| (d.uid, d.reverts));
    let mut prompt = StandardPrompt::custom(message).button(PromptChoice::Proceed, yes);
    if used {
        prompt = prompt.button(PromptChoice::Alternate, tl!("Expand Strokes"));
    }
    let prompt = prompt.button(PromptChoice::Cancel, no).tag(BrushDeleteAsk { doc, params, used });
    dialogs.with(|host| host.open(BrushDeleteQuestion(prompt)));
}

/// The question's message and its Proceed and Cancel labels (`used`: one of the brushes is in use).
fn words(used: bool) -> (&'static str, &'static str, &'static str) {
    if used {
        (
            tl!("Strokes use one or more of these brushes. Expand those strokes or take the brushes off them, and delete the brushes?"),
            tl!("Remove Strokes"),
            tl!("Cancel"),
        )
    } else {
        (tl!("Delete the selected brushes?"), tl!("Yes"), tl!("No"))
    }
}

/// Whether a stroke uses one of `names` (`brush.unused`). `None` when the query fails: the reason is
/// in the status bar and the caller changes nothing.
pub fn used(app: &mut VectorcraftApp, names: &[String]) -> Option<bool> {
    let unused = match app.run("brush.unused", json!({})) {
        Ok(unused) => unused,
        Err(e) => {
            app.status(e);
            return None;
        }
    };
    let unused = unused.get("names").and_then(Value::as_array).cloned().unwrap_or_default();
    Some(names.iter().any(|name| !unused.iter().any(|n| n.as_str() == Some(name))))
}

/// The brush names in `brush.delete` params (`name` or `names`).
fn names(params: &Value) -> Vec<String> {
    match params.get("name").and_then(Value::as_str) {
        Some(name) => vec![name.to_string()],
        None => params.get("names").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
    }
}

/// Runs the command of the answer the question got this frame. Only Yes, Remove Strokes and Expand Strokes act.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some(DialogResult::Ok(mut answer)) = dialogs.with(|host| host.take::<BrushDeleteQuestion>()) else { return };
    let choice = answer.choice;
    let Some(mut ask) = answer.take_tag::<BrushDeleteAsk>() else { return };
    match choice {
        PromptChoice::Proceed => {}
        PromptChoice::Alternate if ask.used => {
            if let Some(params) = ask.params.as_object_mut() {
                params.insert("expandStrokes".into(), json!(true));
            }
        }
        _ => return,
    }
    confirm(app, ask);
}

/// Yes on brushes that a stroke has started to use since the question opened asks again with Remove
/// Strokes, Expand Strokes and Cancel. When another document has become the active one, nothing is deleted.
fn confirm(app: &mut VectorcraftApp, question: BrushDeleteAsk) {
    if !confirmation_is_current(app, question.doc) {
        return;
    }
    if !question.used {
        match used(app, &names(&question.params)) {
            None => return,
            Some(true) => return ask(app, question.params, true),
            Some(false) => {}
        }
    }
    if let Err(e) = app.run("brush.delete", question.params) {
        app.status(e);
    }
}

/// The message of the Delete Brush question open now and whether it is the in-use one.
#[cfg(any(test, feature = "testing"))]
pub fn open_question(app: &VectorcraftApp) -> Option<(String, bool)> {
    let used = app.dialogs()?.with(|host| host.get::<BrushDeleteQuestion>().and_then(|q| q.0.tag_as::<BrushDeleteAsk>().map(|a| a.used)))?;
    Some((words(used).0.to_string(), used))
}

/// Whether the opening Brush confirmation still owns the active drawing's contents.
pub(crate) fn confirmation_is_current(app: &mut VectorcraftApp, opening: Option<(u64, u64)>) -> bool {
    let current = app.session().active().map(|st| (st.uid, st.reverts));
    if opening == current {
        return true;
    }
    if let (Some((document, _)), Some((active, _))) = (opening, current)
        && document == active
    {
        app.status(tl!("The document was reverted. Reopen this dialog to continue."));
    }
    false
}
