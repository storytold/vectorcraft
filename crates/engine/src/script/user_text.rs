//! The text the person has selected with a type tool, or that the Eyedropper holds for one, while a
//! script runs. A run starts with a fresh tool, which holds no text selection, so the session keeps
//! the selection here: the run starts with that text selected ([`super::dom::State::start_text`]),
//! and the tool has it again when the run fails, or ends with the selection the person made.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, TextKind};
use vectorcraft_text::edit;
use vectorcraft_tools::DrawingSelection;

use super::dom::ToolText;
use crate::{Document, NodeId, Session, cmd};

/// What the tool held when the run started.
pub(crate) struct UserText {
    /// The uid of the active document.
    pub(super) uid: u64,
    /// The type object the caret is in.
    frame: NodeId,
    pub(super) tool: &'static str,
    /// The tool's `textSelection` option.
    pub(super) selection: Value,
    /// The tool that ending the edit goes back to (the `prevTool` option).
    pub(super) prev_tool: Value,
    /// The objects that ending the edit selects again, with Select Newly Drawn Objects off.
    before: Option<DrawingSelection>,
    /// Whether the tool made the type, and ending the edit discards it when it is empty.
    new_type: bool,
    /// The document from before the run, which the run's undo step holds once it is made: ending
    /// the edit as the run ends is part of that step.
    pub(super) run_step: Option<Arc<Document>>,
    /// Whether the person chose a tool that does not take the text over while the script ran, which
    /// ends the edit, also when they chose `tool` again after it ([`Self::tool_switched`]), or went
    /// to another document or view, also when they came back ([`Session::leave_user_text`]).
    pub(super) left: bool,
}

impl UserText {
    /// Notes that the person switched from tool `from` to tool `to` while the script ran. A type tool
    /// and the Eyedropper hand selected characters to each other, as they do without a script: `to`
    /// then has the text after the run. Any other switch ends the edit.
    pub(crate) fn tool_switched(&mut self, from: &str, to: &'static str) {
        let holds = crate::tooling::holds_text_selection;
        let hands_on = holds(from) && holds(to) && (from == "eyedropper") != (to == "eyedropper");
        let selected = self.selection.get("story").is_some() || self.selection["anchor"] != self.selection["caret"];
        if !self.left && hands_on && selected {
            self.tool = to;
            self.prev_tool = Value::Null;
        } else {
            self.left = true;
        }
    }

    /// Whether `text` is in the type object the person edits.
    pub(super) fn edits(&self, text: &ToolText) -> bool {
        text.uid == self.uid && text.selection["editing"] == self.frame.0
    }

    /// Ending the edit leaves the objects selected that the script selected.
    pub(super) fn keep_selection(&mut self) {
        self.before = None;
    }
}

impl Session {
    /// Keeps the text the person has selected, before the run's fresh tool ends the edit. `None`
    /// when the tool edits no text.
    pub(super) fn user_text(&mut self) -> Option<UserText> {
        // The type tool behind a lent selection tool. The fresh tool ends the loan anyway.
        let _ = self.give_back_tool(self.last_view);
        let (frame, ..) = cmd::selection_scope(self)?;
        let st = self.active()?;
        let uid = st.uid;
        let NodeKind::Text(t) = &st.doc.node(frame)?.kind else { return None };
        // Ending the edit of new point type that is still empty takes the type away, and selects
        // the objects from before it then.
        let new_type = self.tool.edits_new_type();
        let discarded = new_type && matches!(t.kind, TextKind::Point) && edit::runs_len(&t.runs) == 0;
        let options = self.tool_options();
        let mut selection = json!({"editing": frame.0, "anchor": options["anchor"], "caret": options["caret"]});
        if let Some(story) = options.get("story") {
            selection["story"] = story.clone();
        }
        let before = if discarded { None } else { self.tool.replace_text_reselection(None) };
        let (tool, prev_tool) = (self.tool_id(), options["prevTool"].clone());
        Some(UserText { uid, frame, tool, selection, prev_tool, before, new_type, run_step: None, left: false })
    }

    /// Notes that the person went to another document, or to another view of the same one, while the
    /// script ran, which ends the edit. A script's own switch is not the person's.
    pub(crate) fn leave_user_text(&mut self) {
        if !self.script_in_run
            && let Some(text) = &mut self.script_user_text
        {
            text.left = true;
        }
    }

    /// Whether the tool that held `text`, or the one it was handed to since the run started, is still
    /// the current one, with no other tool chosen by the person in between.
    pub(super) fn keeps_tool_of(&self, text: &UserText) -> bool {
        self.tool_id() == text.tool && !text.left
    }

    /// Whether the active document is the one `text` is in and the type object, or a group it is
    /// in, is still selected there.
    pub(super) fn has_user_text(&self, text: &UserText) -> bool {
        self.active().filter(|st| st.uid == text.uid).is_some_and(|st| {
            matches!(st.doc.node(text.frame).map(|n| &n.kind), Some(NodeKind::Text(_)))
                && std::iter::successors(Some(text.frame), |id| st.doc.parent_of(*id)).any(|id| st.selection.contains(id))
        })
    }

    /// The run failed or did not start: the tool selects the person's text as it did before the
    /// run, unless the person chose another tool meanwhile.
    pub(super) fn restore_user_text(&mut self) {
        let Some(text) = self.script_user_text.take() else { return };
        if self.has_user_text(&text) {
            let selection = text.selection.clone();
            self.give_back_user_text(text, &selection);
        } else {
            self.end_user_text(text);
        }
    }

    /// Gives the text `selection` back to the tool that held `text`. When the person chose another
    /// tool while the script ran, the edit ends.
    pub(super) fn give_back_user_text(&mut self, text: UserText, selection: &Value) {
        if self.keeps_tool_of(&text) {
            let prev_tool = text.prev_tool.clone();
            self.select_user_text(text, selection);
            self.set_tool_option("prevTool", &prev_tool);
        } else {
            self.end_user_text(text);
        }
    }

    /// The current tool, which can hold text, edits `text` with the text `selection`.
    pub(super) fn select_user_text(&mut self, text: UserText, selection: &Value) {
        self.set_tool_option("textSelection", selection);
        self.tool.replace_text_reselection(text.before);
        if text.new_type {
            self.tool.keep_new_type();
        }
    }

    /// Ends the edit of `text`, in its document, as choosing another tool does: new type that is
    /// empty is taken away, and the objects selected before new type are selected again when the
    /// new type is still what is selected. Taking the type away joins the undo step the run made in
    /// the document, so one Undo takes back both.
    pub(super) fn end_user_text(&mut self, mut text: UserText) {
        let Some(index) = self.docs.iter().position(|st| st.uid == text.uid) else { return };
        let active = self.active.replace(index);
        let held = self.make_tool(text.tool);
        let tool = std::mem::replace(&mut self.tool, held);
        let selection = text.selection.clone();
        // An undo group that is open already holds the run's step.
        let grouped = self.explicit_undo_group.is_some() || self.docs.iter().any(|st| st.undo_group.is_some());
        let run_step = text.run_step.take().filter(|_| !grouped);
        self.select_user_text(text, &selection);
        let joins = run_step.is_some();
        if joins {
            self.begin_undo_group();
            if let Some(group) = self.active_mut().and_then(|st| st.undo_group.as_mut()) {
                group.first = run_step;
            }
        }
        let _ = self.deactivate_tool(self.last_view);
        if joins {
            self.end_undo_group(false);
        }
        self.tool = tool;
        self.active = active;
    }

    /// Whether the text the current tool edits is as the last script run left it: the person has
    /// not typed, pressed a key, copied or clicked since.
    pub fn script_left_text(&self) -> bool {
        self.script_text_left.as_ref().is_some_and(|left| *left == self.tool_options())
    }

    /// Notes that the person used the text the current tool edits without a key or a click reaching
    /// the tool, as Copy does ([`Self::script_left_text`]).
    pub fn text_used(&mut self) {
        self.script_text_left = None;
    }

    /// Notes the text the current tool edits as a run ends ([`Self::script_left_text`]).
    pub(super) fn note_text_left(&mut self) {
        self.script_text_left = self.tool_wants_text().then(|| self.tool_options());
    }
}
