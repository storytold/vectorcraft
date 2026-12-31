//! The layer of screen printing marks, and the artboard each mark is on.

use serde_json::Value;
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::bad;

/// The command.
pub const COMMAND: &str = "addon.color.screenMarks";

/// Where a target can go, in the order the command draws them.
const POSITIONS: [&str; 8] = ["topLeft", "top", "topRight", "left", "right", "bottomLeft", "bottom", "bottomRight"];
/// The targets drawn when `positions` is left out.
const DEFAULT_POSITIONS: [&str; 4] = ["top", "bottom", "left", "right"];
/// The object data key that marks the layer (`layer`) and each artboard's group (the artboard's id).
pub const KEY: &str = "vc-screen-print-marks";

/// The target positions `p` asks for, in [`POSITIONS`] order.
pub fn positions(p: &Value) -> Result<Vec<&'static str>> {
    let asked: Vec<&str> = match p.get("positions") {
        None => return Ok(POSITIONS.into_iter().filter(|w| DEFAULT_POSITIONS.contains(w)).collect()),
        Some(Value::Array(a)) => {
            a.iter().map(|v| v.as_str().ok_or_else(|| bad(COMMAND, "`positions` must be a list of position names"))).collect::<Result<_>>()?
        }
        Some(_) => return Err(bad(COMMAND, "`positions` must be a list of position names")),
    };
    for (i, w) in asked.iter().enumerate() {
        if !POSITIONS.contains(w) {
            return Err(bad(COMMAND, format!("`{w}` is not a position: give {}", POSITIONS.join(", "))));
        }
        if asked[..i].contains(w) {
            return Err(bad(COMMAND, format!("`positions` names `{w}` twice")));
        }
    }
    Ok(POSITIONS.into_iter().filter(|w| asked.contains(w)).collect())
}

/// What `n`'s data holds under [`KEY`].
pub fn tag(n: &Node) -> Option<&str> {
    n.extras().attrs.as_deref()?.data.iter().find(|(k, _)| k == KEY).map(|(_, v)| v.as_str())
}

/// The id of the artboard marks group `n` belongs to, from its data.
pub fn owner(n: &Node) -> Option<u32> {
    tag(n)?.parse().ok()
}

/// Make copy `n` of an artboard's marks group belong to the artboard copied with it: its data
/// names artboard `from`, and from now on names `to`. Duplicate Artboards, Alt-drag and paste call
/// it on each copy they make. → whether `n` was such a group.
pub fn retag(n: &mut Node, from: u32, to: u32) -> bool {
    if owner(n) != Some(from) {
        return false;
    }
    let (from, to) = (from.to_string(), to.to_string());
    n.edit_attrs(|a| {
        for (k, v) in a.data.iter_mut() {
            if k == KEY && *v == from {
                v.clone_from(&to);
            }
        }
    });
    true
}

/// Make the marks groups of the deleted artboards with ids `gone` ordinary art: a file opened
/// again can give a new artboard one of those ids, and its marks are drawn afresh.
pub fn release(d: &mut Document, gone: &std::collections::HashSet<u32>) {
    // Groups moved off the marks layer keep their tag and count too.
    let mut groups: Vec<NodeId> = vec![];
    for l in &d.layers {
        l.walk(&mut |n: &Node| {
            if owner(n).is_some_and(|o| gone.contains(&o)) {
                groups.push(n.id);
            }
        });
    }
    for id in groups {
        if let Some(n) = d.node_mut(id) {
            n.edit_attrs(|a| a.data.retain(|(k, _)| k != KEY));
        }
    }
}
