//! Desktop ambientCG actions. The network client is shared with other Craft apps; consent and
//! document/library installation are VectorCraft policy.

use std::sync::atomic::{AtomicBool, Ordering};

pub use craft_material_source::{Client, Download, Encoding, Https, Material, Page, Resolution};
use serde_json::{Value, json};
use vectorcraft_doc::MaterialSource;

use super::{CommandSpec, Result, Session, always, bad, cmd, formats, has_doc, install, name, read_bounded, switch_or, text_param};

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
            "{assetId, title, path: ZIP file} or {assetId, title, dataBase64: ZIP bytes} import an already downloaded ambientCG ZIP with source credit → {name,warnings}",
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
    let check = || if cancel.load(Ordering::Relaxed) { Err(craft_material_source::Error::Cancelled.to_string()) } else { Ok(()) };
    let imported = prepare_archive(material.id(), material.title(), &data, check).map_err(|e| e.to_string())?;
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
    let imported = prepare_archive(material.id(), material.title(), &data, || Ok(()))?;
    install(s, imported, None)
}

fn import_download(s: &mut Session, p: &Value) -> Result<Value> {
    let bytes = match (text_param(p, "path", C)?, text_param(p, "dataBase64", C)?) {
        (Some(path), None) => read_bounded(path, craft_material_source::MAX_DOWNLOAD)?,
        (None, Some(encoded)) => {
            if vectorcraft_format::base64_decoded_len(encoded) > craft_material_source::MAX_DOWNLOAD as u64 {
                return Err(bad(C, "Material archive exceeds the download limit"));
            }
            vectorcraft_format::base64_decode(encoded).ok_or_else(|| bad(C, "Invalid material archive data"))?
        }
        _ => return Err(bad(C, "give either path or dataBase64")),
    };
    let imported = prepare_archive(name(p, "assetId")?, name(p, "title")?, &bytes, || Ok(()))?;
    install(s, imported, None)
}

/// `check` is asked before each texture is read; its error ends the import.
fn prepare_archive(asset: &str, title: &str, data: &[u8], check: impl Fn() -> formats::ReadResult<()>) -> Result<formats::Imported> {
    if asset.is_empty() || asset.len() > 80 || !asset.bytes().all(|b| b.is_ascii_alphanumeric()) || !data.starts_with(b"PK\x03\x04") {
        return Err(bad(C, "Invalid ambientCG material asset"));
    }
    let mut imported = formats::import_zip(data, check).map_err(|e| bad(C, e))?;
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
    fn a_canceled_download_stops_before_its_next_texture_is_read() {
        let mut zip = craft_zip::Writer::new();
        for name in ["Clay005_Color.png", "Clay005_Roughness.png"] {
            zip.add(name, &crate::cmd::materials::tests::png(), craft_zip::Compression::Stored).unwrap();
        }
        let archive = zip.finish().unwrap();
        assert_eq!(prepare_archive("Clay005", "Clay", &archive, || Ok(())).unwrap().preset.surface.maps.len(), 2);
        // Asked before the archive opens and before each of its two textures is read.
        for allowed in [0, 1, 2] {
            let asked = std::cell::Cell::new(0);
            let check = || {
                asked.set(asked.get() + 1);
                if asked.get() > allowed { Err("canceled here".to_string()) } else { Ok(()) }
            };
            let error = prepare_archive("Clay005", "Clay", &archive, check).err().expect("a canceled import makes no material");
            assert!(error.to_string().contains("canceled here"), "{error}");
            assert_eq!(asked.get(), allowed + 1);
        }
    }

    #[test]
    fn a_downloaded_archive_imports_from_its_path_within_the_read_folders() {
        let dir = vectorcraft_testkit::TempDir::new("ambientcg-import");
        let file = dir.join("Clay005_2K-JPG.zip");
        std::fs::write(&file, crate::cmd::materials::tests::texture_zip()).unwrap();
        let path = file.to_string_lossy().into_owned();
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let from_path = json!({"assetId":"Clay005","title":"Clay","path":path});
        let roots = crate::file_access::AutomationRoots::new(&[&dir], &[]).unwrap();
        let result = crate::file_access::confine(roots.as_ref(), || session.execute("material.source.import", &from_path)).unwrap();
        let source = session.doc().unwrap().doc.material(result["name"].as_str().unwrap()).unwrap().source.clone().unwrap();
        assert_eq!((source.provider.as_str(), source.asset_id.as_str()), ("ambientCG", "Clay005"));

        let elsewhere = vectorcraft_testkit::TempDir::new("ambientcg-import-root");
        let roots = crate::file_access::AutomationRoots::new(&[&elsewhere], &[]).unwrap();
        assert!(crate::file_access::confine(roots.as_ref(), || session.execute("material.source.import", &from_path)).is_err());
        let both = json!({"assetId":"Clay005","title":"Clay","path":path,"dataBase64":"UEsDBA=="});
        assert!(session.execute("material.source.import", &both).is_err());
        assert!(session.execute("material.source.import", &json!({"assetId":"Clay005","title":"Clay"})).is_err());
        assert_eq!(session.doc().unwrap().doc.materials.len(), 1);
    }

    #[test]
    fn recorded_material_download_requires_new_consent() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let archive = crate::cmd::materials::tests::texture_zip();
        let imported = prepare_archive("Clay005", "Clay", &archive, || Ok(())).unwrap();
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
        let prepared = prepare_archive("Clay005", "Clay", &archive, || Ok(())).unwrap();
        session.prepared_material_source = Some(PreparedDownload { asset: "Clay005".into(), variant: "1K-JPG", imported: prepared });
        assert!(session.execute("material.source.install", &json!({"assetId":"Clay006","variant":"1K-JPG","consent":true})).is_err());
        assert!(session.doc().unwrap().doc.materials.is_empty());
        let prepared = prepare_archive("Clay005", "Clay", &archive, || Ok(())).unwrap();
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
