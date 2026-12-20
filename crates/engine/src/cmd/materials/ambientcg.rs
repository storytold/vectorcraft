//! Desktop ambientCG actions. The network client is shared with other Craft apps; consent and
//! document/library installation are VectorCraft policy.

use std::sync::atomic::AtomicBool;

pub use craft_material_source::{Client, Download, Encoding, Https, Material, Page, Resolution};
use serde_json::{Value, json};
use vectorcraft_doc::MaterialSource;

use super::{CommandSpec, Result, Session, always, bad, cmd, formats, has_doc, install, name, switch_or};

const C: &str = "material.source";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "material.source.search", "Search AmbientCG Materials", [], None, "{query, offset?: 0, consent: true} search the external CC0 material catalog → {materials, nextOffset}", always, search),
        cmd!(query "material.source.preview", "Preview AmbientCG Material", [], None, "{assetId, consent: true} fetch a provider preview → {dataBase64}", always, preview),
        cmd!(
            "material.source.install",
            "Add AmbientCG Material",
            [],
            None,
            "{assetId, variant: 1K-JPG|1K-PNG|2K-JPG|2K-PNG|4K-JPG|4K-PNG, consent: true} download and add to the active document → {name,warnings}",
            has_doc,
            download
        ),
        cmd!(
            "material.source.import",
            "Import AmbientCG Material",
            [],
            None,
            "{assetId, title, dataBase64} import an already downloaded ambientCG ZIP with source credit → {name,warnings}",
            has_doc,
            import_download
        ),
    ]
}

fn consent(p: &Value) -> Result<()> {
    if switch_or(p, "consent", false, C)? { Ok(()) } else { Err(bad(C, "Consent is required to contact ambientCG")) }
}

pub fn variant(download: &Download) -> &'static str {
    match (download.resolution(), download.encoding()) {
        (Resolution::OneK, Encoding::Jpeg) => "1K-JPG",
        (Resolution::OneK, Encoding::Png) => "1K-PNG",
        (Resolution::TwoK, Encoding::Jpeg) => "2K-JPG",
        (Resolution::TwoK, Encoding::Png) => "2K-PNG",
        (Resolution::FourK, Encoding::Jpeg) => "4K-JPG",
        (Resolution::FourK, Encoding::Png) => "4K-PNG",
    }
}

fn result(material: &Material) -> Value {
    json!({
        "assetId": material.id(), "title": material.title(), "url": material.credit_url(), "license": "CC0-1.0",
        "preview": material.has_preview(),
        "downloads": material.downloads().iter().map(|download| json!({"variant":variant(download), "size":download.size()})).collect::<Vec<_>>()
    })
}

fn search(_: &mut Session, p: &Value) -> Result<Value> {
    consent(p)?;
    let offset = match p.get("offset") {
        Some(offset) => offset.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(C, "invalid search offset"))?,
        None => 0,
    };
    let page = Client::new(Https::default()).search(name(p, "query")?, offset, &AtomicBool::new(false)).map_err(|e| bad(C, e.to_string()))?;
    Ok(json!({"materials":page.materials.iter().map(result).collect::<Vec<_>>(),"nextOffset":page.next_offset}))
}

fn preview(_: &mut Session, p: &Value) -> Result<Value> {
    consent(p)?;
    let client = Client::new(Https::default());
    let cancel = AtomicBool::new(false);
    let material = client.lookup(name(p, "assetId")?, &cancel).map_err(|e| bad(C, e.to_string()))?;
    let data = client.preview(&material, &cancel).map_err(|e| bad(C, e.to_string()))?.ok_or_else(|| bad(C, "This material has no preview"))?;
    Ok(json!({"dataBase64": vectorcraft_format::base64_encode(&data)}))
}

/// Parsed and decoded away from the UI thread. Only the matching command may take it from
/// the session, so the desktop and automation paths use the same transactional install.
pub struct PreparedDownload {
    asset: String,
    variant: &'static str,
    imported: formats::Imported,
}

pub fn prepare_download(material: &Material, selected: &Download, cancel: &AtomicBool) -> std::result::Result<PreparedDownload, String> {
    if !material.downloads().contains(selected) {
        return Err("The selected archive does not belong to this material".into());
    }
    let data = Client::new(Https::default()).download(selected, cancel).map_err(|e| e.to_string())?;
    let imported = prepare_archive(material.id(), material.title(), data).map_err(|e| e.to_string())?;
    Ok(PreparedDownload { asset: material.id().into(), variant: variant(selected), imported })
}

fn download(s: &mut Session, p: &Value) -> Result<Value> {
    consent(p)?;
    if s.replaying() {
        return Err(bad(C, "Recorded ambientCG downloads require new consent. Download the material again or import its local archive."));
    }
    s.doc()?;
    let id = name(p, "assetId")?;
    let requested = name(p, "variant")?;
    if let Some(prepared) = s.prepared_material_source.take() {
        if prepared.asset != id || prepared.variant != requested {
            return Err(bad(C, "The prepared material does not match the selected archive"));
        }
        return install(s, prepared.imported, None);
    }
    let client = Client::new(Https::default());
    let cancel = AtomicBool::new(false);
    let material = client.lookup(id, &cancel).map_err(|e| bad(C, e.to_string()))?;
    let selected = material
        .downloads()
        .iter()
        .find(|download| variant(download) == requested)
        .ok_or_else(|| bad(C, "This material has no such texture archive"))?;
    let data = client.download(selected, &cancel).map_err(|e| bad(C, e.to_string()))?;
    let imported = prepare_archive(material.id(), material.title(), data)?;
    install(s, imported, None)
}

fn import_download(s: &mut Session, p: &Value) -> Result<Value> {
    let encoded = name(p, "dataBase64")?;
    if vectorcraft_format::base64_decoded_len(encoded) > craft_material_source::MAX_DOWNLOAD as u64 {
        return Err(bad(C, "Material archive exceeds the download limit"));
    }
    let bytes = vectorcraft_format::base64_decode(encoded).ok_or_else(|| bad(C, "Invalid material archive data"))?;
    let imported = prepare_archive(name(p, "assetId")?, name(p, "title")?, bytes)?;
    install(s, imported, None)
}

fn prepare_archive(asset: &str, title: &str, data: Vec<u8>) -> Result<formats::Imported> {
    if asset.is_empty() || asset.len() > 80 || !asset.bytes().all(|b| b.is_ascii_alphanumeric()) || !data.starts_with(b"PK\x03\x04") {
        return Err(bad(C, "Invalid ambientCG material asset"));
    }
    let mut imported = formats::import(&format!("{asset}.zip"), data, |_| Err("Missing material texture".into())).map_err(|e| bad(C, e))?;
    imported.preset.source = Some(MaterialSource {
        provider: "ambientCG".into(),
        asset_id: asset.into(),
        url: format!("https://ambientcg.com/a/{asset}"),
        licence: "CC0-1.0".into(),
    });
    imported.preset.name = title.into();
    if !imported.preset.valid() {
        return Err(bad(C, "Invalid material title or surface"));
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_material_commands_require_explicit_consent() {
        let mut session = Session::new();
        assert!(session.execute("material.source.search", &json!({"query":"wood"})).is_err());
        assert!(session.execute("material.source.preview", &json!({"assetId":"Clay005"})).is_err());
        assert!(session.execute("material.source.search", &json!({"query":"wood","consent":false})).is_err());
    }

    #[test]
    fn recorded_material_download_requires_new_consent() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let archive = crate::cmd::materials::tests::texture_zip();
        let imported = prepare_archive("Clay005", "Clay", archive).unwrap();
        session.prepared_material_source = Some(PreparedDownload { asset: "Clay005".into(), variant: "1K-JPG", imported });
        let params = json!({"assetId":"Clay005","variant":"1K-JPG","consent":true});
        session.set_replaying(true);
        let error = session.execute("material.source.install", &params).unwrap_err();
        assert!(error.to_string().contains("new consent"), "{error}");
        assert!(session.doc().unwrap().doc.materials.is_empty());
        session.set_replaying(false);
        assert!(session.execute("material.source.install", &params).is_ok());
        assert_eq!(session.doc().unwrap().doc.materials.len(), 1);
    }

    #[test]
    fn downloaded_material_keeps_attribution_through_editable_package_exchange() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let archive = crate::cmd::materials::tests::texture_zip();
        let prepared = prepare_archive("Clay005", "Clay", archive.clone()).unwrap();
        session.prepared_material_source = Some(PreparedDownload { asset: "Clay005".into(), variant: "1K-JPG", imported: prepared });
        assert!(session.execute("material.source.install", &json!({"assetId":"Clay006","variant":"1K-JPG","consent":true})).is_err());
        assert!(session.doc().unwrap().doc.materials.is_empty());
        let prepared = prepare_archive("Clay005", "Clay", archive).unwrap();
        session.prepared_material_source = Some(PreparedDownload { asset: "Clay005".into(), variant: "1K-JPG", imported: prepared });
        let result = session.execute("material.source.install", &json!({"assetId":"Clay005","variant":"1K-JPG","consent":true})).unwrap();
        let name = result["name"].as_str().unwrap();
        let source = session.doc().unwrap().doc.material(name).unwrap().source.clone().unwrap();
        assert_eq!(source.provider, "ambientCG");
        assert_eq!(source.asset_id, "Clay005");
        assert_eq!(source.licence, "CC0-1.0");
        assert_eq!(source.url, "https://ambientcg.com/a/Clay005");
        let exported = session.execute("material.export", &json!({"name":name,"format":"zip"})).unwrap();
        let imported =
            session.execute("material.import", &json!({"name":"Clay.zip","materialName":"Copy","dataBase64":exported["dataBase64"]})).unwrap();
        assert_eq!(session.doc().unwrap().doc.material(imported["name"].as_str().unwrap()).unwrap().source.as_ref(), Some(&source));
    }
}
