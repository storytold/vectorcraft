//! `document.psdInfo`: what a PSD or PSB file holds, without decoding its pixels.

use serde_json::{Value, json};
use vectorcraft_import::psdsource::PsdSource;

use super::load::err;
use super::psdlayers::info;
use super::reader::Source;
use super::{Result, Session, access, psdcomps, source};

const INFO: &str = "document.psdInfo";

/// `document.psdInfo`. A file on disk is read by the parts it needs.
pub(super) fn psd_info(_: &mut Session, p: &Value) -> Result<Value> {
    let on_disk = match p.get("path").and_then(Value::as_str) {
        Some(path) => access::open_document_file(path)?,
        None => None,
    };
    let Some(file) = on_disk else { return tell(Source::Borrowed(&source(p, INFO)?.bytes)) };
    let file = Source::File(&file);
    let told = tell(file);
    file.finish()?;
    told
}

/// What the PSD or PSB file `file` holds.
pub(super) fn tell(file: Source<'_>) -> Result<Value> {
    let file = PsdSource::from(file);
    let (i, comps) = (info(&file), psdcomps::comps(&file));
    file.check()?;
    let i = i.map_err(|e| super::psd_comp_cancelled(&e).unwrap_or_else(|| err(e)))?;
    let (comps, comps_error): (Vec<Value>, _) = match comps {
        Ok(comps) => (comps.into_iter().map(|c| json!({"id": c.id, "name": c.name, "comment": c.comment})).collect(), None),
        Err(error) => {
            if let Some(cancelled) = super::psd_comp_cancelled(&error) {
                return Err(cancelled);
            }
            (vec![], Some(error))
        }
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
