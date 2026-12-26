use serde_json::json;

pub(crate) mod tests {
    use super::super::text_import::test_support as host;
    use super::*;

    #[test]
    fn every_warning_of_a_place_read_on_the_ui_thread_stays_in_the_status_bar() {
        let dxf = |pairs: &[(i32, &str)]| pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes();
        let xref = |name: &'static str, path: &'static str| [(0, "BLOCK"), (2, name), (70, "4"), (10, "0"), (20, "0"), (1, path), (0, "ENDBLK")];
        let insert = |name: &'static str| [(0, "INSERT"), (2, name), (10, "0"), (20, "0")];
        let mut pairs = vec![(0, "SECTION"), (2, "BLOCKS")];
        pairs.extend(xref("Plan", "absent-plan.dxf"));
        pairs.extend(xref("Door", "absent-door.dxf"));
        pairs.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
        pairs.extend(insert("Plan"));
        pairs.extend(insert("Door"));
        pairs.extend([(0, "LINE"), (10, "0"), (20, "0"), (11, "5"), (21, "5"), (0, "ENDSEC"), (0, "EOF")]);
        let bytes = dxf(&pairs);
        let mut app = host::app();
        assert!(!crate::placing::available(&app));
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let p = json!({"name": "host.dxf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "template": false, "dxf": {}});
        crate::place::run_for_user(&mut app, &p).unwrap();
        assert!(app.ui.status.starts_with("Placed with 2 notes:"), "{}", app.ui.status);
        let (_, notes) = app.ui.status_notes.clone().unwrap();
        for name in ["`Plan`", "`Door`"] {
            assert!(notes.iter().any(|n| n.contains(name) && n.contains("wasn't found")), "{name}: {notes:?}");
        }
    }
}
