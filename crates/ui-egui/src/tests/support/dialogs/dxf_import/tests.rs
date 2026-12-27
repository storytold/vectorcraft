/// A millimetre drawing: a line in model space and a circle on a paper layout.
pub(in crate::dialogs) fn drawing() -> Vec<u8> {
    let pairs: &[(i32, &str)] = &[
        (0, "SECTION"),
        (2, "HEADER"),
        (9, "$INSUNITS"),
        (70, "4"),
        (0, "ENDSEC"),
        (0, "SECTION"),
        (2, "ENTITIES"),
        (0, "LINE"),
        (8, "Walls"),
        (10, "0"),
        (20, "0"),
        (11, "100"),
        (21, "50"),
        (0, "CIRCLE"),
        (67, "1"),
        (10, "0"),
        (20, "0"),
        (40, "5"),
        (0, "ENDSEC"),
        (0, "EOF"),
    ];
    pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

fn set(app: &VectorcraftApp, k: &str, v: Value) {
    host::set(app, KIND, k, v);
}

fn actual_dialog() -> Panel {
    let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 800.0));
    io::open_bytes(&mut panel.app(), "plan.dxf", &drawing(), None).unwrap();
    panel.frame();
    panel
}

fn accept_and_check_width(panel: &mut Panel, unit: Unit, width: f64) {
    panel.click("OK");
    panel.frame();
    assert!(!host::is_open(&panel.app(), KIND));
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.units, unit);
    assert!((doc.artboards[0].rect.width() - width).abs() < 1e-6, "the imported drawing uses the accepted layout, unit and scale");
}

/// A drawing referencing `plan.dxf`, which is not beside it, and a drawing of one line moved to
/// another folder: their paths, in a folder removed with the guard.
fn missing_reference(name: &str) -> (String, String, impl Drop + use<>) {
    struct Gone(std::path::PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("vectorcraft-dxf-xref-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("moved")).unwrap();
    let dxf = |pairs: &[(i32, &str)]| pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes();
    let host = dxf(&[
        (0, "SECTION"),
        (2, "BLOCKS"),
        (0, "BLOCK"),
        (2, "Plan"),
        (70, "4"),
        (10, "0"),
        (20, "0"),
        (1, "plan.dxf"),
        (0, "ENDBLK"),
        (0, "ENDSEC"),
        (0, "SECTION"),
        (2, "ENTITIES"),
        (0, "INSERT"),
        (2, "Plan"),
        (10, "0"),
        (20, "0"),
        (0, "ENDSEC"),
        (0, "EOF"),
    ]);
    let line = dxf(&[(0, "SECTION"), (2, "ENTITIES"), (0, "LINE"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "ENDSEC"), (0, "EOF")]);
    let (host_path, moved) = (dir.join("host.dxf"), dir.join("moved").join("plan.dxf"));
    std::fs::write(&host_path, host).unwrap();
    std::fs::write(&moved, line).unwrap();
    (host_path.to_string_lossy().into_owned(), moved.to_string_lossy().into_owned(), Gone(dir))
}
