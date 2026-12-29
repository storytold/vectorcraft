//! `cargo xtask bundle`: build the release app and wrap it as `dist/VectorCraft.app` (macOS), with the
//! committed app icon `assets/app-icon/vectorcraft.icns` (regenerate it with `packaging/icons.sh`)
//! the font folder in `Contents/Resources/fonts` (`cargo xtask font-folder`) and the AppleScript
//! dictionary (`packaging/macos/scripting.sh`).

use std::path::Path;
use std::process::Command;

pub fn run(root: &Path) -> Result<(), String> {
    let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cargo.current_dir(root).args(["build", "--release", "-p", "vectorcraft", "-p", "vectorcraft-cli"]);
    if cfg!(target_os = "macos") {
        cargo.args(["-p", "vectorcraft-ql"]);
    }
    let status = cargo.status().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("release build failed".into());
    }
    let target = std::env::var("CARGO_TARGET_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| root.join("target"));
    let bundle = root.join("dist/VectorCraft.app");
    let app = bundle.join("Contents");
    let _ = std::fs::remove_dir_all(&bundle);
    std::fs::create_dir_all(app.join("MacOS")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(app.join("Resources")).map_err(|e| e.to_string())?;
    let gui = app.join("MacOS/VectorCraft");
    let cli = app.join("MacOS/vectorcraft-cli");
    std::fs::copy(target.join("release/vectorcraft"), &gui).map_err(|e| format!("copy app: {e}"))?;
    std::fs::copy(target.join("release/vectorcraft-cli"), &cli).map_err(|e| format!("copy cli: {e}"))?;
    std::fs::copy(root.join("assets/app-icon/vectorcraft.icns"), app.join("Resources/VectorCraft.icns")).map_err(|e| format!("copy icon: {e}"))?;
    crate::font_folder::write_from_env(root, &app.join("Resources/fonts"), &[&gui, &cli], false).map_err(|e| format!("font folder: {e}"))?;
    let sha = std::env::var("VECTORCRAFT_BUILD_SHA").unwrap_or_else(|_| "unknown".into());
    std::fs::write(app.join("Info.plist"), info_plist(env!("CARGO_PKG_VERSION"), &sha)).map_err(|e| e.to_string())?;
    if cfg!(target_os = "macos") {
        let status =
            Command::new("bash").arg(root.join("packaging/macos/scripting.sh")).arg("stage").arg(&bundle).status().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("staging the AppleScript dictionary failed".into());
        }
        let quicklook = root.join("packaging/macos/quicklook");
        let status = Command::new("bash")
            .arg(quicklook.join("stage.sh"))
            .arg(&bundle)
            .arg(target.join("release"))
            .arg(env!("CARGO_PKG_VERSION"))
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("staging Finder extensions failed".into());
        }
        let entitlements = quicklook.join("entitlements.plist");
        for name in ["VectorCraftThumbnail", "VectorCraftPreview"] {
            let appex = app.join(format!("PlugIns/{name}.appex"));
            codesign(&appex.join("Contents/MacOS").join(name), Some(&entitlements))?;
            codesign(&appex, Some(&entitlements))?;
        }
        codesign(&app.join("MacOS/vectorcraft-cli"), None)?;
        codesign(&bundle, None)?;
    }
    println!("built {}", bundle.display());
    Ok(())
}

fn codesign(path: &Path, entitlements: Option<&Path>) -> Result<(), String> {
    let mut sign = Command::new("codesign");
    sign.args(["--force", "--sign", "-", "--options", "runtime", "--timestamp=none"]);
    if let Some(entitlements) = entitlements {
        sign.arg("--entitlements").arg(entitlements);
    }
    let status = sign.arg(path).status().map_err(|e| format!("codesign: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("codesign failed for {}", path.display())) }
}

/// The release `Info.plist` template, which `packaging/macos/package.sh` fills in the same way: the
/// development bundle declares the same document types (Finder opens them with the app).
const INFO_PLIST: &str = include_str!("../../packaging/macos/Info.plist.in");

/// The bundle's `Info.plist`: [`INFO_PLIST`] for `version` and the build commit `sha`.
fn info_plist(version: &str, sha: &str) -> String {
    let short = version.split('-').next().unwrap_or(version);
    INFO_PLIST.replace("@VERSION@", version).replace("@SHORT_VERSION@", short).replace("@BUILD_SHA@", sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// File types and wording a raster image editor's packaging carries (lowercase).
    const RASTER_EDITOR: &[&str] = &["pcraft", "psd", "psb", "qoi", "photo", "rastergraphics", "image editor"];

    fn text_files(dir: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                text_files(&p, out);
            } else if let Ok(t) = std::fs::read_to_string(&p) {
                out.push((p.display().to_string(), t.to_ascii_lowercase()));
            }
        }
    }

    #[test]
    fn packaging_describes_a_vector_app() {
        let mut files = vec![];
        text_files(&crate::root().join("packaging"), &mut files);
        assert!(files.len() > 5, "packaging files found");
        for (path, text) in &files {
            for w in RASTER_EDITOR {
                assert!(!text.contains(w), "{path} mentions `{w}`");
            }
        }
        let read = |p: &str| std::fs::read_to_string(crate::root().join(p)).unwrap();
        let plist = read("packaging/macos/Info.plist.in");
        assert!(plist.contains("<array><string>vectorcraft</string><string>drawcraft</string></array>"), "native format extensions");
        assert!(read("packaging/linux/ai.storyteller.vectorcraft.desktop").contains("Categories=Graphics;2DGraphics;VectorGraphics;"));
        assert!(read("packaging/linux/ai.storyteller.vectorcraft.metainfo.xml.in").contains("<category>VectorGraphics</category>"));
    }

    #[test]
    fn dev_bundle_plist_is_the_release_one() {
        let p = info_plist("1.2.3-rc.1", "abc123");
        assert!(p.contains("<string>1.2.3</string>") && p.contains("<string>1.2.3-rc.1</string>"), "{p}");
        assert!(p.contains("<string>abc123</string>"));
        assert!(!p.contains('@'), "every placeholder filled");
        assert!(p.contains("<key>CFBundleDocumentTypes</key>") && p.contains("<string>pdf</string>"), "Finder opens files with it");
    }
}
