//! `app.doScript(action, set, dialogs?)`: plays an action of the Actions panel inside the script's
//! run, as the VBScript reference's `DoScript` method of the Application object describes it
//! (<https://web.archive.org/web/20170621180804/https://wwwimages.adobe.com/content/dam/Adobe/en/devnet/illustrator/sdk/CC2015_3/Illustrator%20VBScript%20Reference.pdf>).
//!
//! The actions a run can play come with its request (`script.run`'s `actions`), each with the steps
//! that playback runs: the included steps, those of a recorded `command.batch` one by one. In the app
//! they are the Actions panel's.
//!
//! VectorCraft's own rules, which the reference does not state:
//! - The action and its set are matched by their exact names; a name that matches no action, or
//!   more than one, throws before any step runs.
//! - The call returns when every step has run, or when the run is asked to stop. Each step runs as `vc.run` runs a command: it joins
//!   the run's transaction and its one undo step for each changed document, it is counted as a host
//!   call, it reads and writes files only where the script may, and a step that fails is put back
//!   and throws an error that names the step and the action, while the steps before it stay done.
//! - A step a script may not run ([`super::refused_call`]), a step whose command the engine
//!   does not have (a View menu step, or one that plays an action), and a stop throw before any step
//!   runs, as does such a command among those an `action.batch` step plays. An action cannot play
//!   another action, so it cannot play itself.
//! - `dialogs` is `true` or `false` (default `false`); VectorCraft's steps open no dialogs, so it
//!   changes nothing.

use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_js::{Data, HostError, HostMember};
pub use vectorcraft_script::actions::*;

use super::{Host, Link, command_value, current, refused_call};
use crate::cmd::fileio::save_without_file;

/// The members of `app` this module adds.
pub(super) fn app_members(link: &Link) -> Vec<super::dom::Described> {
    let l = link.clone();
    let play = Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        h.charge_call(16 + a.iter().map(super::data_size).sum::<u64>())?;
        do_script(&h, &a)
    });
    let info = super::dom::returns("undefined", &[("action", "string"), ("set", "string"), ("dialogs", "boolean")]);
    let mut members = vec![("doScript".to_string(), HostMember::Method(play), info)];
    members.extend(["loadAction", "unloadAction"].map(|name| super::dom::later(link, "Application", name)));
    members
}

fn arg(a: &[Data], i: usize) -> &Data {
    a.get(i).unwrap_or(&Data::Undefined)
}

/// `app.doScript(action, set, dialogs?)`, its arguments after `this`.
fn do_script(h: &Host, a: &[Data]) -> std::result::Result<Data, HostError> {
    if a.len() > 4 {
        return Err(HostError::Type("doScript takes an action's name, its set's name and dialogs".into()));
    }
    let (Data::String(action), Data::String(set)) = (arg(a, 1), arg(a, 2)) else {
        return Err(HostError::Type("doScript needs the action's name and its set's name, as strings".into()));
    };
    if action.is_empty() || set.is_empty() {
        return Err(HostError::Error("doScript needs the action's name and its set's name".into()));
    }
    if action.len() > MAX_NAME_BYTES || set.len() > MAX_NAME_BYTES {
        return Err(HostError::Range(format!("an action's or a set's name is at most {MAX_NAME_BYTES} bytes")));
    }
    if !matches!(arg(a, 3), Data::Undefined | Data::Bool(_)) {
        return Err(HostError::Type("doScript's dialogs must be true or false".into()));
    }
    // A palette's handler that a palette's `update()` runs plays the actions of the run that showed
    // the palette, as the handler's own run would.
    let handler = h.palette_actions.borrow();
    let actions = handler.as_deref().unwrap_or(&h.actions);
    let found: Vec<&Playable> = actions.iter().filter(|p| p.set == *set && p.name == *action).take(2).collect();
    let p = match found.as_slice() {
        [p] => (*p).clone(),
        [] if !actions.iter().any(|p| p.set == *set) => return Err(HostError::Error(format!("there is no action set “{}”", shown(set)))),
        [] => return Err(HostError::Error(format!("the set “{}” has no action “{}”", shown(set), shown(action)))),
        _ => return Err(HostError::Error(format!("the set “{}” has more than one action “{}”", shown(set), shown(action)))),
    };
    drop(handler);
    if p.steps.is_empty() {
        return Err(HostError::Error(format!("the action “{}” has no included steps", shown(&p.name))));
    }
    // Every step is checked before the first runs, so a step that cannot run leaves the documents as
    // they were.
    for s in &p.steps {
        if let Some((place, id)) = refused_step(s) {
            let name = shown(&p.name);
            return Err(HostError::Error(if id == STOP_STEP {
                format!("step {place} of “{name}” is a stop, which a script cannot wait at")
            } else {
                format!("step {place} of “{name}” runs `{}`, which a script cannot run", shown(&id))
            }));
        }
    }
    let mut art = crate::action_art::ActionArt::default();
    for s in &p.steps {
        // A run asked to stop runs no further step; the realm ends it at its next instruction and
        // puts the documents back.
        if h.session.borrow().script_stop.is_set() {
            break;
        }
        h.charge_call(16 + s.id.len() as u64 + s.bytes)?;
        super::dom::flush(h)?;
        super::dom::settle_text_selection(h)?;
        super::dom::settle_clip_marks(h)?;
        // Saved steps run as they run in the Actions panel: keys their commands no longer read are
        // passed over.
        // A document whose active artboard the script chose, or whose artboards the script added or
        // removed, uses its active artboard by id, not the index the run started with, nor the
        // Artboard tool's selection from the start of the run.
        let chosen = h.session.borrow().active().and_then(|st| {
            h.dom.chosen_artboards.borrow().iter().find(|(uid, reverts)| *uid == st.uid && *reverts == st.reverts)?;
            Some((st.uid, super::dom::active_artboard(st)))
        });
        let active = match &chosen {
            Some(chosen) => std::slice::from_ref(chosen),
            None => h.active_artboards.as_slice(),
        };
        let picks = h.artboard_picks.as_ref().filter(|(uid, _)| !chosen.as_ref().is_some_and(|(c, _)| c == uid));
        let start = Start { active, picks, batch: s.artboard };
        let mut params = on_active_artboard(&h.session.borrow(), &start, &s.id, &s.params);
        // Each step of a recorded Batch run remembers its paint, as when the panel plays the action.
        if s.id == "action.batch"
            && let Some(params) = params.as_object_mut()
        {
            params.insert(crate::cmd::fileio::REMEMBERS_EACH_PAINT.into(), Value::Bool(true));
        }
        let outer = h.session.borrow_mut().set_replaying(true);
        // A save step that writes no file fails, as when the panel plays the action.
        let roots = s.no_files.then(crate::file_access::AutomationRoots::none);
        let step_art = art.prepare(&h.session.borrow(), &s.id, &mut params);
        let r = step_art.map_err(HostError::Error).and_then(|step_art| {
            let (_, reply) = crate::file_access::confine(roots.as_ref(), || command_value(h, &s.id, &params))?;
            art.ran(&h.session.borrow(), &s.id, &step_art);
            save_without_file(&s.id, &reply).map_or(Ok(()), |reason| Err(HostError::Error(reason.to_string())))
        });
        h.session.borrow_mut().set_replaying(outer);
        super::dom::settle_clip_marks(h)?;
        super::dom::forget_removed(h)?;
        if let Err(e) = r {
            let named = |m: String| format!("action step {} of “{}” (`{}`) failed: {m}", s.place, shown(&p.name), shown(&s.id));
            return Err(match e {
                HostError::Error(m) | HostError::Type(m) | HostError::Range(m) | HostError::Syntax(m) => HostError::Error(named(m)),
                other => other,
            });
        }
    }
    Ok(Data::Undefined)
}

/// The place and command of the first command step `s` would run that a script may not run: the
/// step itself, or one of the `commands` an `action.batch` step plays on each file (placed as the
/// batch's place and its own, as in `3.2`). A stop, a command a script may not run and a command the
/// engine does not have are refused.
fn refused_step(s: &Step) -> Option<(String, String)> {
    let refused = |id: &str, params: &Value| id == STOP_STEP || refused_call(id, params) || crate::find_command(id).is_none();
    if refused(&s.id, &s.params) {
        return Some((s.place.clone(), s.id.clone()));
    }
    if s.id != "action.batch" {
        return None;
    }
    let commands = s.params.get("commands").and_then(Value::as_array)?;
    commands.iter().enumerate().find_map(|(k, c)| {
        let id = c.get("command").and_then(Value::as_str).unwrap_or("");
        refused(id, c.get("params").unwrap_or(&Value::Null)).then(|| (format!("{}.{}", s.place, k + 1), id.to_owned()))
    })
}

/// `params` of step `id`, with the active artboard of the active document added as a
/// `command.batch` given that artboard adds it when the Actions panel plays the step: `artboard` for
/// the commands that act on the active artboard, `index` for Fit to Artwork Bounds and Fit to
/// Selected Art. The active artboard is the index `start` gives for the document (its index as the
/// run started, which the view keeps), past the last artboard the last one, as the view shows it
/// after a step deletes artboards; a document the run opened has its own ([`super::dom`]'s). While
/// the Artboard tool has several artboards selected, a Fit to Artwork Bounds step gets those as its
/// `indices` instead, and a paste step gets none (it pastes on them). The run gives the tool fresh
/// state, which drops its selection, so while the tool is still the Artboard tool and has none, the
/// selection [`Start::picks`] holds for the document as the run started applies: a Fit to Artwork
/// Bounds step gets those as its `indices` and a paste step as its `artboards`, the ones past the
/// last artboard left out, and only while two or more remain. A step of a recorded `command.batch`
/// that names its `artboard` ([`Start::batch`]) gets that artboard instead of the active one, past
/// the last artboard the last one, and none in a document without artboards, as `command.batch`
/// gives it. A paste step in a document without artboards, or one that names `artboards`, and a Fit
/// to Artwork Bounds step that names `indices`, get none. A key the step gives is kept.
pub(crate) fn on_active_artboard(s: &crate::Session, start: &Start<'_>, id: &str, params: &Value) -> Value {
    let mut params = params.clone();
    let Some(st) = s.active() else { return params };
    let n = st.doc.artboards.len();
    let active = match (start.batch, start.active.iter().find(|(uid, _)| *uid == st.uid)) {
        (Some(_), _) if n == 0 => return params,
        (Some(a), _) => usize::try_from(a).map_or(n - 1, |a| a.min(n - 1)),
        (None, Some((_, i))) => (*i).min(n.saturating_sub(1)),
        (None, None) => super::dom::active_artboard(st),
    };
    let paste = matches!(id, "edit.pasteInPlace" | "edit.pasteInFront" | "edit.pasteInBack");
    let fit_art = id == "artboard.fitToArt";
    let key = if crate::ON_ACTIVE_ARTBOARD.contains(&id) {
        "artboard"
    } else if crate::FIT_ACTIVE_ARTBOARD.contains(&id) {
        "index"
    } else {
        return params;
    };
    let Some(p) = params.as_object_mut() else { return params };
    if p.contains_key(key) || (fit_art && p.contains_key("indices")) || (paste && (n == 0 || p.contains_key("artboards"))) {
        return params;
    }
    let picks = if paste || fit_art { crate::cmd::artboard_tool_picks(s) } else { Vec::new() };
    let kept: Vec<usize> = match start.picks {
        Some((uid, list)) if picks.is_empty() && (paste || fit_art) && *uid == st.uid && s.tool_id() == "artboard" => {
            list.iter().copied().filter(|i| *i < n).collect()
        }
        _ => Vec::new(),
    };
    if kept.len() >= 2 {
        p.insert((if fit_art { "indices" } else { "artboards" }).into(), json!(kept));
    } else if picks.is_empty() {
        p.insert(key.into(), json!(active));
    } else if fit_art {
        p.insert("indices".into(), json!(picks));
    }
    params
}

/// What [`on_active_artboard`] reads besides the session: the index of each open document's active
/// artboard as the run started, by document uid; the Artboard tool's selection as the run started,
/// with its document's uid; and the `artboard` a step's recorded `command.batch` names.
pub(crate) struct Start<'a> {
    pub active: &'a [(u64, usize)],
    pub picks: Option<&'a (u64, Vec<usize>)>,
    pub batch: Option<u64>,
}
