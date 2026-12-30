use serde_json::json;
use vectorcraft_engine::Session;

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
}
