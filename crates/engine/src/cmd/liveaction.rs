//! Live Action: the active document's list of commands recorded as they run, shown by the
//! Live Action panel ([`vectorcraft_doc::LiveAction`]). The list lives with the session, is
//! not an undo step and does not change the document; only padlocked entries are saved with
//! it, when the persist setting allows. These commands are not journaled: an action or a
//! replay naming entries by id would name another document's list.

use serde_json::{Value, json};
use vectorcraft_doc::Lock;

use super::{CommandSpec, Result, Session, bad, bool_or, cmd, has_doc, text_param, u64_req};

/// Register the Live Action commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "liveAction.list",
            "Live Action List",
            [],
            None,
            "{} the active document's Live Action list and its settings: the recorded entries and groups in order (each entry: {id, name, command, params, lock: none|history|full, pauseType, hotkey?}; each group: {id, name, lock, collapsed, hotkey?, children}), plus {limit, recordingPaused, persistLocked} → {liveAction}",
            has_doc,
            list
        ),
        cmd!(
            query "liveAction.rename",
            "Rename Live Action Entry",
            [],
            None,
            "{id: an entry's or a group's id, name: string (not empty after spaces at the ends are removed)} rename the entry or group in the Live Action list. An unknown id or an empty name is an error and changes nothing → {id, name}",
            has_doc,
            rename
        ),
        cmd!(
            query "liveAction.setLock",
            "Set Live Action Padlock",
            [],
            None,
            "{id: an entry's or a group's id, lock: none|history|full} set the item's padlock: none leaves it removable; history keeps it from being deleted, rearranged or removed by the history limit; full adds protection when the list is cleared, and its entries are saved with the document while the persist setting is on. An unknown id or lock is an error → {id, lock}",
            has_doc,
            set_lock
        ),
        cmd!(
            query "liveAction.setPauseType",
            "Pause Recording a Command Type",
            [],
            None,
            "{id: an entry's id, paused?: bool (default true)} tick or untick the entry's field that pauses recording commands of its type: while any entry of a type is ticked, new commands of that type are not recorded. An unknown id is an error → {id, paused}",
            has_doc,
            set_pause_type
        ),
        cmd!(
            query "liveAction.clearPauseTypes",
            "Resume Recording All Command Types",
            [],
            None,
            "{} untick every entry's pause-recording field, so every command type is recorded again → {cleared: true}",
            has_doc,
            clear_pause_types
        ),
        cmd!(
            query "liveAction.delete",
            "Delete Live Action Entry",
            [],
            None,
            "{id: an entry's or a group's id} delete the item from the Live Action list. A padlocked item stays, and so does a group holding a padlocked entry; a group left with fewer than two entries is disbanded. An unknown id is an error → {deleted: whether the item went}",
            has_doc,
            delete
        ),
        cmd!(
            query "liveAction.clear",
            "Clear Live Action List",
            [],
            None,
            "{} clear the Live Action list, keeping only fully padlocked entries and groups → {cleared: true}",
            has_doc,
            clear
        ),
        cmd!(
            query "liveAction.move",
            "Move Live Action Entry",
            [],
            None,
            "{id: an entry's or a group's id, parent?: a group's id (omitted: the top level), index: the place among that level's entries} move the item in the Live Action list. Padlocked items do not move; a group left with fewer than two entries is disbanded; a group cannot go inside a group. An unknown id is an error → {moved: whether the item moved}",
            has_doc,
            move_item
        ),
        cmd!(
            query "liveAction.group",
            "Group Live Action Entries",
            [],
            None,
            "{id: an entry's id, target: an entry's id} drop the entry on the target entry: the pair becomes a group (or the entry joins the target's group). Padlocked entries do not move. An unknown id is an error → {group: the group's id, or null when they could not be grouped}",
            has_doc,
            group
        ),
        cmd!(
            query "liveAction.setCollapsed",
            "Collapse Live Action Group",
            [],
            None,
            "{id: a group's id, collapsed?: bool (default true)} collapse or expand the group in the Live Action list. An unknown id is an error → {id, collapsed}",
            has_doc,
            set_collapsed
        ),
        cmd!(
            query "liveAction.play",
            "Play Live Action Entry",
            [],
            None,
            "{id: an entry's or a group's id} play the entry (its one command) or the group (its entries in order) as one batch: one undo step, as the Actions panel plays an action. An unknown id, or one with nothing to play, is an error → the batch's result",
            has_doc,
            play
        ),
        cmd!(
            query "liveAction.steps",
            "Live Action Steps",
            [],
            None,
            "{id: an entry's or a group's id} the steps the item plays, in order (what saving it as an action records): [{command, params}], with the item's name → {name, steps}",
            has_doc,
            steps
        ),
        cmd!(
            query "liveAction.setRecording",
            "Pause Live Action Recording",
            [],
            None,
            "{paused?: bool (default true)} pause or resume recording commands into the Live Action list → {recordingPaused}",
            has_doc,
            set_recording
        ),
        cmd!(
            query "liveAction.setLimit",
            "Set Live Action History Limit",
            [],
            None,
            "{limit: a count of entries (0 keeps none)} set the history limit: at most this many entries are kept, the oldest removable ones going first; padlocked entries stay. A negative or non-numeric limit is an error → {limit}",
            has_doc,
            set_limit
        ),
        cmd!(
            query "liveAction.setPersistLocked",
            "Persist Padlocked Live Action Entries",
            [],
            None,
            "{persist?: bool (default true)} whether padlocked entries are saved with the document and appear when it is reopened, instead of being cleared when the file is closed → {persistLocked}",
            has_doc,
            set_persist_locked
        ),
        cmd!(
            query "liveAction.setHotkey",
            "Set Live Action Function Key",
            [],
            None,
            "{id: an entry's or a group's id, hotkey?: a function key such as F5 (empty or omitted clears it)} assign the key that plays the entry or group. An unknown id is an error → {id, hotkey}",
            has_doc,
            set_hotkey
        ),
    ]
}

fn live<'a>(s: &'a mut Session, _cmd: &str) -> Result<&'a mut vectorcraft_doc::LiveAction> {
    Ok(&mut s.doc_mut()?.live_action)
}

fn lock_param(p: &Value, cmd: &str) -> Result<Lock> {
    match text_param(p, "lock", cmd)? {
        Some("none") => Ok(Lock::None),
        Some("history") => Ok(Lock::History),
        Some("full") => Ok(Lock::Full),
        _ => Err(bad(cmd, "`lock` must be none, history or full")),
    }
}

fn lock_name(lock: Lock) -> &'static str {
    match lock {
        Lock::None => "none",
        Lock::History => "history",
        Lock::Full => "full",
    }
}

fn list(s: &mut Session, _p: &Value) -> Result<Value> {
    let live = &s.doc()?.live_action;
    Ok(json!({ "liveAction": serde_json::to_value(live).unwrap_or(Value::Null) }))
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.rename";
    let id = u64_req(p, "id", C)?;
    let name = text_param(p, "name", C)?.unwrap_or_default();
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(bad(C, "`name` must not be empty"));
    }
    if !live(s, C)?.rename(id, name.clone()) {
        return Err(bad(C, format!("no Live Action item {id}")));
    }
    Ok(json!({ "id": id, "name": name }))
}

fn set_lock(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.setLock";
    let id = u64_req(p, "id", C)?;
    let lock = lock_param(p, C)?;
    if !live(s, C)?.set_lock(id, lock) {
        return Err(bad(C, format!("no Live Action item {id}")));
    }
    Ok(json!({ "id": id, "lock": lock_name(lock) }))
}

fn set_pause_type(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.setPauseType";
    let id = u64_req(p, "id", C)?;
    let paused = bool_or(p, "paused", true);
    if !live(s, C)?.set_pause_type(id, paused) {
        return Err(bad(C, format!("no Live Action entry {id}")));
    }
    Ok(json!({ "id": id, "paused": paused }))
}

fn clear_pause_types(s: &mut Session, _p: &Value) -> Result<Value> {
    live(s, "liveAction.clearPauseTypes")?.clear_pause_types();
    Ok(json!({ "cleared": true }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.delete";
    let id = u64_req(p, "id", C)?;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() && live.find_group(id).is_none() {
        return Err(bad(C, format!("no Live Action item {id}")));
    }
    Ok(json!({ "deleted": live.delete(id) }))
}

fn clear(s: &mut Session, _p: &Value) -> Result<Value> {
    live(s, "liveAction.clear")?.clear();
    Ok(json!({ "cleared": true }))
}

fn move_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.move";
    let id = u64_req(p, "id", C)?;
    let parent = match p.get("parent") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`parent` must be a group id"))?),
    };
    let index = p.get("index").and_then(Value::as_u64).ok_or_else(|| bad(C, "`index` must be a count"))? as usize;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() && live.find_group(id).is_none() {
        return Err(bad(C, format!("no Live Action item {id}")));
    }
    Ok(json!({ "moved": live.move_to(id, parent, index) }))
}

fn group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.group";
    let id = u64_req(p, "id", C)?;
    let target = u64_req(p, "target", C)?;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() || live.find_entry(target).is_none() {
        return Err(bad(C, format!("no Live Action entry {id} or {target}")));
    }
    Ok(json!({ "group": live.group_onto(id, target) }))
}

fn set_collapsed(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.setCollapsed";
    let id = u64_req(p, "id", C)?;
    let collapsed = bool_or(p, "collapsed", true);
    if !live(s, C)?.set_collapsed(id, collapsed) {
        return Err(bad(C, format!("no Live Action group {id}")));
    }
    Ok(json!({ "id": id, "collapsed": collapsed }))
}

fn play(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.play";
    let id = u64_req(p, "id", C)?;
    let live = &s.doc()?.live_action;
    let (name, steps) = if let Some(entry) = live.find_entry(id) {
        (entry.name.clone(), live.steps(id))
    } else if let Some(group) = live.find_group(id) {
        (group.name.clone(), live.steps(id))
    } else {
        return Err(bad(C, format!("no Live Action item {id}")));
    };
    if steps.is_empty() {
        return Err(bad(C, "nothing to play"));
    }
    // The recorded params are the journal's; replay takes the replay-only values out, as
    // an action's steps do (a recorded SVG Source edit keeps only its `recorded` value).
    let commands: Vec<Value> = steps
        .iter()
        .map(|(command, params)| {
            let mut params = params.clone();
            crate::command_sets::strip_replay_only(command, &mut params);
            json!({ "command": command, "params": params })
        })
        .collect();
    s.execute("command.batch", &json!({ "label": name, "commands": commands }))
}

fn steps(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.steps";
    let id = u64_req(p, "id", C)?;
    let live = &s.doc()?.live_action;
    let name = if let Some(entry) = live.find_entry(id) {
        entry.name.clone()
    } else if let Some(group) = live.find_group(id) {
        group.name.clone()
    } else {
        return Err(bad(C, format!("no Live Action item {id}")));
    };
    let steps: Vec<Value> = live
        .steps(id)
        .iter()
        .map(|(command, params)| {
            let mut params = params.clone();
            crate::command_sets::strip_replay_only(command, &mut params);
            json!({ "command": command, "params": params })
        })
        .collect();
    Ok(json!({ "name": name, "steps": steps }))
}

fn set_recording(s: &mut Session, p: &Value) -> Result<Value> {
    let paused = bool_or(p, "paused", true);
    live(s, "liveAction.setRecording")?.recording_paused = paused;
    Ok(json!({ "recordingPaused": paused }))
}

fn set_limit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.setLimit";
    let limit = p.get("limit").and_then(Value::as_u64).ok_or_else(|| bad(C, "`limit` must be a count of entries"))? as usize;
    live(s, C)?.set_limit(limit);
    Ok(json!({ "limit": limit }))
}

fn set_persist_locked(s: &mut Session, p: &Value) -> Result<Value> {
    let persist = bool_or(p, "persist", true);
    live(s, "liveAction.setPersistLocked")?.persist_locked = persist;
    Ok(json!({ "persistLocked": persist }))
}

fn set_hotkey(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "liveAction.setHotkey";
    let id = u64_req(p, "id", C)?;
    let hotkey = text_param(p, "hotkey", C)?.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    if !live(s, C)?.set_hotkey(id, hotkey.clone()) {
        return Err(bad(C, format!("no Live Action item {id}")));
    }
    Ok(json!({ "id": id, "hotkey": hotkey }))
}
