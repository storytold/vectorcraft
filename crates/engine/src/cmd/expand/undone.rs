//! The steps of Expand whose edit was undone because of the document that it would have made, such as one nested
//! past the limit. The other steps still run.

use serde_json::Value;

use super::{EngineError, FillEffects, NO_GRADIENT_FILLS, NOTHING_TO_EXPAND, Result, append_warning, with_dropped};
use crate::TOO_DEEP;
use crate::session::OUT_OF_RANGE;

/// Why each undone step of an Expand was undone, in the order of the steps.
#[derive(Default)]
pub(super) struct Undone(Vec<(String, EngineError)>);

impl Undone {
    /// Note the `error` that undid a step, with the `warning` for it. An error that stops the whole command, such as a
    /// cancellation, is returned.
    fn note(&mut self, warning: String, error: EngineError) -> Result<()> {
        if stops_command(&error) {
            return Err(error);
        }
        self.0.push((warning, error));
        Ok(())
    }

    /// Note the `error` of the Expand Appearance step when it refuses the document that the step made
    /// ([`refuses_result`]). An error that stops the whole command is returned, and any other one is left out.
    pub(super) fn note_appearance(&mut self, error: EngineError) -> Result<()> {
        if stops_command(&error) || refuses_result(&error) {
            self.note(format!("Expand could not expand effects: {error}"), error)?;
        }
        Ok(())
    }

    /// Note the `error` of the step that outlines the type when it refuses the document that the step made
    /// ([`refuses_result`]). The refusals of incomplete outlines are errors of Expand, and any other error is
    /// left out.
    pub(super) fn note_type(&mut self, error: EngineError) -> Result<()> {
        if super::super::typecmd::is_incomplete_outline_refusal(&error) {
            return Err(error);
        }
        if stops_command(&error) || refuses_result(&error) {
            self.note(format!("Expand left the type as it was: {error}"), error)?;
        }
        Ok(())
    }

    /// Run `expand`, the step for the gradient fills.
    pub(super) fn gradient_fills(&mut self, effects: &mut FillEffects, expand: impl FnOnce(&mut FillEffects) -> Result<()>) -> Result<()> {
        match fill_step(effects, expand) {
            Some(error) => self.note(format!("Expand left the gradient fills as they were: {error}"), error),
            None => Ok(()),
        }
    }

    /// Run `expand`, the step for the pattern fills.
    pub(super) fn pattern_fills(&mut self, effects: &mut FillEffects, expand: impl FnOnce(&mut FillEffects) -> Result<()>) -> Result<()> {
        match fill_step(effects, expand) {
            Some(error) => self.note(format!("Expand left the pattern fills as they were: {error}"), error),
            None => Ok(()),
        }
    }

    /// Add the warning of each undone step to Expand's `reply`.
    pub(super) fn add_warnings(&self, reply: &mut Value) {
        for (warning, _) in &self.0 {
            append_warning(reply, warning);
        }
    }

    /// Expand's error when no step changed anything: why the first undone step was undone.
    pub(super) fn into_error(self) -> Option<EngineError> {
        self.0.into_iter().next().map(|(_, error)| error)
    }
}

/// Why `expand` was undone, or `None` when it expanded fills or found none. The objects that the effects of an
/// undone step made do not count, and the paths that keep their strokes are those from before it.
fn fill_step(effects: &mut FillEffects, expand: impl FnOnce(&mut FillEffects) -> Result<()>) -> Option<EngineError> {
    let objects_left = effects.objects.left;
    let Err(error) = with_dropped(|| expand(effects)) else {
        effects.follow_strokes();
        return None;
    };
    effects.objects.left = objects_left;
    effects.stroke_copies.clear();
    let none_found = matches!(&error, EngineError::Other(message) if message == NO_GRADIENT_FILLS || message == NOTHING_TO_EXPAND);
    (!none_found).then_some(error)
}

/// Whether `error` ends the command: its caller stopped it, or the session takes no edits.
fn stops_command(error: &EngineError) -> bool {
    matches!(error, EngineError::Cancelled | EngineError::Busy | EngineError::PluginBusy)
}

/// Whether `error` refuses the document that an edit made: nested too deep, or past the canvas.
fn refuses_result(error: &EngineError) -> bool {
    matches!(error, EngineError::Other(message) if message == TOO_DEEP || message == OUT_OF_RANGE)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;

    use super::super::{AppearanceExpansion, EffectObjects, NodeId, Session};
    use super::*;
    use crate::cmd::effectcmd::expand_appearance_except;

    fn refusal(message: &str) -> EngineError {
        EngineError::Other(message.into())
    }

    fn reason(undone: Undone) -> Option<String> {
        undone.into_error().map(|e| e.to_string())
    }

    #[test]
    fn an_undone_fill_step_gives_its_reason_and_its_objects_back() {
        for (message, noted) in [(OUT_OF_RANGE, true), (NOTHING_TO_EXPAND, false), (NO_GRADIENT_FILLS, false)] {
            let mut effects = FillEffects { left_stroked: vec![NodeId(7)], ..FillEffects::new() };
            let (mut undone, before) = (Undone::default(), effects.objects.left);
            let step = |effects: &mut FillEffects| {
                effects.objects.left -= 5;
                effects.stroke_copies.insert(NodeId(7), vec![NodeId(8)]);
                Err(refusal(message))
            };
            undone.pattern_fills(&mut effects, step).unwrap();
            assert_eq!(effects.objects.left, before, "{message}");
            undone.pattern_fills(&mut effects, |_| Ok(())).unwrap();
            assert_eq!(effects.left_stroked, [NodeId(7)], "{message}");
            assert_eq!(reason(undone), noted.then(|| message.to_string()));
        }
    }

    #[test]
    fn undone_steps_give_warnings_in_order_and_the_first_reason_as_an_error() {
        let mut effects = FillEffects::new();
        let mut undone = Undone::default();
        undone.gradient_fills(&mut effects, |_| Err(refusal(TOO_DEEP))).unwrap();
        undone.pattern_fills(&mut effects, |_| Err(refusal(OUT_OF_RANGE))).unwrap();

        let mut reply = json!({});
        undone.add_warnings(&mut reply);
        assert_eq!(
            reply["warningDetails"],
            json!([
                format!("Expand left the gradient fills as they were: {TOO_DEEP}"),
                format!("Expand left the pattern fills as they were: {OUT_OF_RANGE}"),
            ])
        );
        assert_eq!(reason(undone).as_deref(), Some(TOO_DEEP));
    }

    #[test]
    fn undone_appearance_expansion_restores_the_object_budget() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap();
        let rect = rect["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 50, "copies": 1}})).unwrap();
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {"x": 5, "y": 5, "blur": 0}})).unwrap();
        let refused = (0..=vectorcraft_doc::MAX_DEPTH).find_map(|_| s.execute("object.group", &json!({})).err());
        assert_eq!(refused.unwrap().to_string(), TOO_DEEP);
        s.execute("select.set", &json!({"ids": [rect]})).unwrap();

        let mut objects = EffectObjects::new();
        objects.whole.insert(NodeId(rect));
        let (left, whole) = (objects.left, objects.whole.clone());

        let mut unrestored = EffectObjects { left, whole: whole.clone(), held: HashSet::new() };
        let error = expand_appearance_except(&mut s, &json!({}), &mut Vec::new(), true, &mut unrestored).unwrap_err();
        assert_eq!(error.to_string(), TOO_DEEP);
        assert!(unrestored.left < left, "the refused expansion spent part of the object budget");

        let mut undone = Undone::default();
        AppearanceExpansion::run(&mut s, &mut Vec::new(), &mut objects, &mut undone).unwrap();
        assert_eq!(objects.left, left);
        assert_eq!(objects.whole, whole);
        assert_eq!(reason(undone).as_deref(), Some(TOO_DEEP));
    }

    #[test]
    fn a_cancellation_and_a_busy_session_end_the_command() {
        for stop in [|| EngineError::Cancelled, || EngineError::Busy, || EngineError::PluginBusy] {
            let mut effects = FillEffects::new();
            let mut undone = Undone::default();
            let ends = [
                undone.gradient_fills(&mut effects, |_| Err(stop())),
                undone.pattern_fills(&mut effects, |_| Err(stop())),
                undone.note_appearance(stop()),
            ];
            for end in ends {
                assert_eq!(end.unwrap_err().to_string(), stop().to_string());
            }
            assert_eq!(reason(undone), None);
        }
    }

    #[test]
    fn only_a_refused_result_of_expand_appearance_is_noted() {
        for (message, noted) in [(TOO_DEEP, true), (OUT_OF_RANGE, true), ("Expand Appearance: the selection has a basic appearance", false)] {
            let mut undone = Undone::default();
            undone.note_appearance(refusal(message)).unwrap();
            assert_eq!(reason(undone), noted.then(|| message.to_string()));
        }
    }
}
