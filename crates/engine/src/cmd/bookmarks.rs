//! History panel bookmarks: a name and a note on a state of the undo history ([`crate::history::Bookmark`]).
//! They are not undo steps, do not change the document and are not saved with it.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc, index_opt, text_param, u64_req};

/// The most characters a bookmark's name holds.
pub const MAX_NAME_CHARS: usize = 256;

/// The most characters a bookmark's note holds.
pub const MAX_NOTE_CHARS: usize = 4096;

/// The error message for bookmark changes that need to trim histories while trimming is blocked.
pub const CHANGE_BLOCKED: &str = "finish the running script or close open undo groups before changing bookmarks";

/// The trimmed history row label, cut to the name limit, or `Bookmark` for a blank label.
pub fn default_name(label: &str) -> &str {
    let label = label.trim();
    if label.is_empty() {
        return "Bookmark";
    }
    let end = label.char_indices().nth(MAX_NAME_CHARS).map_or(label.len(), |(i, _)| i);
    label[..end].trim_end()
}

/// Register the bookmark commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        // Not journaled: an action or a replay would bookmark rows of another document, and a
        // bookmark is not saved.
        cmd!(
            query "history.addBookmark",
            "Add Bookmark",
            [],
            None,
            "{index?: a row of the History panel (0: the oldest state kept; default: the current state), name?: string (default: the trimmed name of the row's step cut to 256 characters, `Bookmark` for a blank step name, or `Open` for row 0; 1–256 characters after spaces at the ends are removed), note?: string (default: none; at most 4,096 characters including whitespace, preserved as entered)} put a bookmark on that state: the History panel shows its name, note and a picture of the document at that state on the row. A state holds one bookmark. A bookmark is not an undo step, does not change the document and is not saved with it; Undo and Redo keep it, a change recorded without an undo step keeps the current state's bookmark on it, and it is removed when its state leaves the history (History States limit, the memory budget, Clear History, or a new edit that clears the steps to redo). Keep or cancel an edit in progress before adding a bookmark. This includes typing, a drag, a dialog preview, and a pending tool edit. Adding or changing a bookmark while a script is running or an undo group is open in any document returns an error and leaves every history unchanged. This command cannot run as a `command.batch` step. The bookmark counts against the shared history memory budget. Adding it can trim the oldest steps in open documents. The result's `index` is the row after trimming. If trimming would remove the bookmarked state, the command returns an error and leaves every history unchanged. An index that names no state, a state that already has a bookmark, and an empty name, or a name or note that is not a string or is too long are errors and change nothing → {id, index, name, note}",
            has_doc,
            add_bookmark
        ),
        // Editing and removing name a bookmark by its id in this document, so they are not
        // journaled (an action recorded with them would name another document's bookmark).
        cmd!(
            query "history.editBookmark",
            "Edit Bookmark",
            [],
            None,
            "{id: a bookmark's id, name?: string (1–256 characters after spaces at the ends are removed), note?: string (at most 4,096 characters including whitespace, preserved as entered; empty removes the note)} rename the bookmark or change its note. Omitted fields keep their values. A change while a script is running or an undo group is open in any document returns an error and leaves every history unchanged. This command cannot run as a `command.batch` step. An edit can trim the oldest steps in open documents to meet the shared history memory budget. If trimming would remove the edited bookmark's state, the command returns an error and leaves every history unchanged. An unknown id, an empty name, or a name or note that is not a string or is too long are errors and change nothing → {id, name, note, changed: false when both were already as given}",
            has_doc,
            edit_bookmark
        ),
        cmd!(
            query "history.removeBookmark",
            "Remove Bookmark",
            [],
            None,
            "{id: a bookmark's id} remove the bookmark; its state and the steps stay. This command cannot run as a `command.batch` step. An unknown id is an error → {removed: id}",
            has_doc,
            remove_bookmark
        ),
        cmd!(
            query "history.bookmarks",
            "Bookmarks",
            [],
            None,
            "{} the active document's bookmarks, in the order they were added. During an interaction preview, the current row refers to the committed state → {current: the current state's row, bookmarks: [{id, index: its row of the History panel, name, note}]}",
            has_doc,
            list_bookmarks
        ),
    ]
}

/// The bookmark name `p` gives, without the spaces at its ends: `None` when left out.
fn name_param(p: &Value, cmd: &str) -> Result<Option<String>> {
    let Some(name) = text_param(p, "name", cmd)? else { return Ok(None) };
    let name = name.trim();
    if name.is_empty() {
        return Err(bad(cmd, "`name` must not be empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(bad(cmd, format!("`name` must be at most {MAX_NAME_CHARS} characters")));
    }
    Ok(Some(name.to_owned()))
}

/// The bookmark note `p` gives as entered: `None` when left out.
fn note_param(p: &Value, cmd: &str) -> Result<Option<String>> {
    let Some(note) = text_param(p, "note", cmd)? else { return Ok(None) };
    if note.chars().count() > MAX_NOTE_CHARS {
        return Err(bad(cmd, format!("`note` must be at most {MAX_NOTE_CHARS} characters")));
    }
    Ok(Some(note.to_owned()))
}

/// The English name of row `row`'s step ([`crate::HistoryEntry::described`]): `Open` for the
/// document as opened.
fn step_name(st: &crate::DocState, row: usize) -> String {
    let h = &st.history;
    let step = row.checked_sub(1).and_then(|i| h.undo.iter().chain(h.redo.iter().rev()).nth(i));
    step.map_or_else(|| "Open".to_owned(), crate::HistoryEntry::described)
}

/// Whether the command changes the history's bookmarks.
pub(crate) fn changes_bookmarks(id: &str) -> bool {
    matches!(id, "history.addBookmark" | "history.editBookmark" | "history.removeBookmark")
}

/// Refuse params that are neither an object nor null (none given): each name looked up in them
/// would read as left out.
fn require_object(p: &Value, cmd: &str) -> Result<()> {
    if !p.is_null() && !p.is_object() {
        return Err(bad(cmd, "params must be an object or null"));
    }
    Ok(())
}

/// Refuse malformed params, and bookmark changes inside a batch, whose successful steps are
/// journaled.
fn require_standalone(s: &Session, p: &Value, cmd: &str) -> Result<()> {
    require_object(p, cmd)?;
    if s.batch_stash.is_some() {
        return Err(bad(cmd, "bookmark changes cannot run as batch steps"));
    }
    Ok(())
}

/// Apply a bookmark change and trim the shared history budget. Restore every history if the
/// changed bookmark's state was trimmed.
fn change_and_trim<T>(
    s: &mut Session,
    cmd: &str,
    change: impl FnOnce(&mut crate::History) -> Result<u64>,
    kept: impl FnOnce(&crate::DocState, u64) -> Option<T>,
) -> Result<T> {
    if !s.can_change_bookmarks() {
        return Err(bad(cmd, CHANGE_BLOCKED));
    }
    let histories: Vec<_> = s.docs.iter().map(|d| d.history.clone()).collect();
    let seen = s.histories_seen.clone();
    let id = change(&mut s.doc_mut()?.history)?;
    s.trim_histories();
    if let Some(result) = kept(s.doc()?, id) {
        return Ok(result);
    }
    for (doc, history) in s.docs.iter_mut().zip(histories) {
        doc.history = history;
    }
    s.histories_seen = seen;
    Err(bad(cmd, "the history's memory budget has no room for a bookmark on that state"))
}

fn add_bookmark(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "history.addBookmark";
    require_standalone(s, p, C)?;
    s.follow_bookmarks();
    let name = name_param(p, C)?;
    let note = note_param(p, C)?.unwrap_or_default();
    let st = s.doc()?;
    // Keeping the edit would add a step, and clear the steps to redo: the caller keeps it first.
    if st.interaction.is_some() || st.undo_group.is_some() || s.tool_waiting() {
        return Err(bad(C, "keep or cancel the edit in progress first"));
    }
    let now = st.history_document();
    let state = match index_opt(p, "index", C)? {
        None => now.clone(),
        Some(row) => {
            let v = &p["index"];
            st.history.state(now, row).ok_or_else(|| bad(C, format!("no history state {v}")))?.clone()
        }
    };
    if let Some(b) = st.history.bookmarks().iter().find(|b| b.marks(&state)) {
        return Err(bad(C, format!("that state already has bookmark {}", b.id)));
    }
    let row = st.history.state_row(now, &state).ok_or_else(|| bad(C, "that history state is no longer available"))?;
    let name = name.unwrap_or_else(|| default_name(&step_name(st, row)).to_owned());
    let (id, row) = change_and_trim(
        s,
        C,
        |h| Ok(h.add_bookmark(&state, name.clone(), note.clone())),
        |st, id| {
            let b = st.history.bookmark(id)?;
            st.history.bookmark_row(st.history_document(), b).map(|row| (id, row))
        },
    )?;
    Ok(json!({ "id": id, "index": row, "name": name, "note": note }))
}

fn edit_bookmark(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "history.editBookmark";
    require_standalone(s, p, C)?;
    s.follow_bookmarks();
    let id = u64_req(p, "id", C)?;
    let name = name_param(p, C)?;
    let note = note_param(p, C)?;
    let b = s.doc()?.history.bookmark(id).ok_or_else(|| bad(C, format!("no bookmark {id}")))?;
    if !s.can_change_bookmarks() {
        return Err(bad(C, CHANGE_BLOCKED));
    }
    let name = name.filter(|name| name != &b.name);
    let note = note.filter(|note| note != &b.note);
    let changed = name.is_some() || note.is_some();
    let result = json!({ "id": id, "name": name.as_ref().unwrap_or(&b.name), "note": note.as_ref().unwrap_or(&b.note), "changed": changed });
    if changed {
        change_and_trim(
            s,
            C,
            |h| {
                let b = h.bookmark_mut(id).ok_or_else(|| bad(C, format!("no bookmark {id}")))?;
                if let Some(name) = name {
                    b.name = name;
                }
                if let Some(note) = note {
                    b.note = note;
                }
                Ok(id)
            },
            |st, id| st.history.bookmark(id).map(|_| ()),
        )?;
    }
    Ok(result)
}

fn remove_bookmark(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "history.removeBookmark";
    require_standalone(s, p, C)?;
    s.follow_bookmarks();
    let id = u64_req(p, "id", C)?;
    let st = s.doc_mut()?;
    if !st.history.remove_bookmark(id) {
        return Err(bad(C, format!("no bookmark {id}")));
    }
    Ok(json!({ "removed": id }))
}

fn list_bookmarks(s: &mut Session, p: &Value) -> Result<Value> {
    require_object(p, "history.bookmarks")?;
    s.follow_bookmarks();
    let st = s.doc()?;
    let h = &st.history;
    let now = st.history_document();
    let current = h.undo.len();
    let mut rows: HashMap<_, Option<usize>> = h.bookmarks().iter().filter_map(|b| Some((Arc::as_ptr(&b.state()?), None))).collect();
    let mut remaining = rows.len();
    // Match History::bookmark_row's precedence: the current state first, then the earliest undo or redo row.
    let states = std::iter::once((current, now))
        .chain(h.undo.iter().enumerate().map(|(row, entry)| (row, &entry.doc)))
        .chain(h.redo.iter().rev().enumerate().map(|(row, entry)| (current + row + 1, &entry.doc)));
    for (row, state) in states {
        if remaining == 0 {
            break;
        }
        if let Some(found) = rows.get_mut(&Arc::as_ptr(state))
            && found.is_none()
        {
            *found = Some(row);
            remaining -= 1;
        }
    }
    let bookmarks: Vec<Value> = h
        .bookmarks()
        .iter()
        .filter_map(|b| {
            let row = rows.get(&Arc::as_ptr(&b.state()?)).copied().flatten()?;
            Some(json!({ "id": b.id, "index": row, "name": b.name, "note": b.note }))
        })
        .collect();
    Ok(json!({ "current": current, "bookmarks": bookmarks }))
}
