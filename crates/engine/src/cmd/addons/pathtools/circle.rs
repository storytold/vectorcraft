//! The combined Bounding / Inscribed Circle command used by the shared dialog.

use serde_json::{Value, json};

use super::super::super::{CommandSpec, bad, cmd, number_or, switch_or};
use super::{bounding, inscribed};
use crate::{Result, Session};

#[cfg(test)]
mod tests;

/// The command the shared mode, offset and preview dialog runs.
pub(crate) const COMMAND: &str = "addon.pathtools.circle";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.circle",
        "Bounding/Inscribed Circle",
        ["Object", "Plug-ins", "Path Precision Tools"],
        None,
        "{bounding?: bool (default true: Bounding/Circumscribed; false: Inscribed), offset?: pt (0 or more; default 0: added to the bounding radius or kept as clearance inside the inscribed circle), each?: bool (default false: only for Bounding; one circle around the whole selection, true: one around each selected object)} add the selected circle or circles with the current paint on top of the current layer or isolated group, selected, as one undo step. Bounding preserves Add Bounding Circle's outline rules and canvas limit. Inscribed preserves Add Inscribed Circle's closed-path, fill-rule, precision and complexity rules. A positive offset increases the bounding radius or decreases the safe inscribed radius by that amount; it is an error when no positive inscribed radius remains. Preview shows the selected mode and offset; Cancel restores the document → {id: the first circle, ids, skipped?}",
        bounding::whole_objects,
        circle
    )]
}

fn circle(s: &mut Session, p: &Value) -> Result<Value> {
    let is_bounding = switch_or(p, "bounding", true, COMMAND)?;
    let offset = number_or(p, "offset", 0.0, COMMAND)?;
    if !(offset.is_finite() && offset >= 0.0) {
        return Err(bad(COMMAND, "`offset` must be 0 or more"));
    }
    let each = switch_or(p, "each", false, COMMAND)?;
    if is_bounding {
        bounding::bounding_circle(s, &json!({ "offset": offset, "each": each }))
    } else {
        // `each` is disabled in the dialog for this mode: the existing inscribed command always
        // creates one circle per selected closed path or compound path.
        inscribed::inscribed_circle_with_offset(s, offset)
    }
}
