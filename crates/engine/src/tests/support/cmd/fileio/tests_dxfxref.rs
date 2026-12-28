/// A fresh folder for one test (removed when dropped).
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-dxfxref-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plans")).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
    fn write(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.file(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dxf(blocks: &[(i32, &str)], entities: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "BLOCKS")];
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.extend([(0, "ENDSEC"), (0, "EOF")]);
    p.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

/// A drawing inserting external reference `Plan`, which names `stored`.
fn host(stored: &str) -> Vec<u8> {
    let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (3, "Plan"), (1, stored), (0, "ENDBLK")];
    dxf(&blocks, &[(0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")])
}

/// A drawing of one line.
fn plan() -> Vec<u8> {
    dxf(&[], &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0")])
}

fn symbols(s: &Session) -> Vec<String> {
    s.documents()[s.active_index().unwrap()].doc.symbols.iter().map(|y| y.name.clone()).collect()
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}
