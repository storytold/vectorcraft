//! Window › Info (`info.readout`): the selection's size and the active tool's readout, as the Info
//! panel shows them.

use serde_json::{Value, json};

use super::{CommandSpec, Result, Session, always, cmd};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "info.readout",
        "Info",
        [],
        None,
        "{} → {tool: the active tool's id, width?, height?: the selection's size on the page in pt, measured square to the page even when its bounding box is rotated (the combined bounds of direct-selected anchors and whole objects in a mixed selection), measured as prefs usePreviewBounds says; left out with nothing selected, boundsApproximate?: true when measuring the bounds reaches the work limit for transformed geometry or preview effects, readout?: what the Info panel shows for the tool in use: {kind: \"drag\", dx, dy, distance, angle} while the Selection, Direct Selection or Group Selection tool moves the selection or the Gradient tool draws a gradient vector on the art; {kind: \"scale\", width, height} (percent) during a Scale tool drag; {kind: \"rotate\", center: [x, y], angle: deg counter-clockwise, as object.rotate takes it} and {kind: \"reflect\", center, angle: the axis in deg counter-clockwise from horizontal, as object.reflect takes it} during a Rotate or Reflect tool drag; {kind: \"shear\", center, axis: the line the art slides along, in deg counter-clockwise on the page (0 for a horizontal shear and 90 for a vertical one, plus the angle of a turned bounding box), angle: deg, both as object.shear takes them} during a Shear tool drag; {kind: \"brush\", brush: name|null} while the Paintbrush is the tool; left out for any other tool and between drags. Lengths are in pt, a drag's angle is in deg counter-clockwise from the x axis, and center is the center of the selection's bounding box as the drag has carried it, in document coordinates}",
        always,
        readout
    )]
}

impl Session {
    /// The selection's width and height as the Info panel shows them, square to the page
    /// ([`Session::selection_page_bounds`]). None with nothing selected.
    pub fn info_size(&self) -> Option<(f64, f64)> {
        self.selection_page_bounds().map(|r| (r.width(), r.height()))
    }
}

fn readout(s: &mut Session, _: &Value) -> Result<Value> {
    let mut out = json!({ "tool": s.tool_id() });
    if let Some(measured) = s.selection_page_readout() {
        out["width"] = json!(measured.rect.width());
        out["height"] = json!(measured.rect.height());
        if measured.approximate {
            out["boundsApproximate"] = json!(true);
        }
    }
    if let Some(r) = s.tool_readout() {
        out["readout"] = r.to_json();
    }
    Ok(out)
}
