//! `document.psdInfo`: what a PSD or PSB file holds, without decoding its pixels.

use serde_json::{Value, json};

use super::load::err;
use super::psdlayers::info;
use super::{Result, Session, psdcomps, source};

const INFO: &str = "document.psdInfo";

/// `document.psdInfo`.
pub(super) fn psd_info(_: &mut Session, p: &Value) -> Result<Value> {
    let bytes = source(p, INFO)?.bytes;
    let i = info(&bytes).map_err(err)?;
    let (comps, comps_error): (Vec<Value>, _) = match psdcomps::comps(&bytes) {
        Ok(comps) => (comps.into_iter().map(|c| json!({"id": c.id, "name": c.name, "comment": c.comment})).collect(), None),
        Err(error) => (vec![], Some(error)),
    };
    let mut result = json!({
        "format": if i.psb { "psb" } else { "psd" },
        "width": i.width,
        "height": i.height,
        "layers": i.layers,
        "hiddenLayers": i.hidden,
        "groups": i.groups,
        "slices": i.slices,
        "layerComps": comps,
    });
    if let Some(error) = comps_error {
        result["layerCompsError"] = json!(error);
    }
    Ok(result)
}
