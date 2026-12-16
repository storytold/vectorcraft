//! `document.open` of an SVG whose images link to files: relative links are found in the SVG's
//! folder and stay linked (Links reports them), missing ones warn and are listed in
//! `missingLinks` with a placeholder; File → Place reads them the same way.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_doc::{ImageObject, NodeKind};

use super::*;

#[test]
fn svg_open_sizing_prefers_the_command_then_the_file_handling_setting() {
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let data = vectorcraft_format::base64_encode(source);
    let mut session = Session::new();
    let options = |mode: Option<&str>| {
        let mut params = json!({"name": "sizing.svg", "dataBase64": data});
        if let Some(mode) = mode {
            params["svgSizing"] = json!(mode);
        }
        params
    };
    let open = |session: &mut Session, mode| {
        let result = session.execute("document.open", &options(mode)).unwrap();
        assert_eq!(result["restored"], false, "{result}");
        session.doc().unwrap().doc.artboards[0].rect.width()
    };
    assert_eq!(open(&mut session, None), 96.0);
    assert_eq!(open(&mut session, Some("standard")), 72.0);
    session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": true})).unwrap();
    assert_eq!(open(&mut session, None), 72.0);
    assert_eq!(open(&mut session, Some("legacy")), 96.0);
    let tabs = session.docs.len();
    for invalid in [json!("invalid"), json!(true)] {
        let mut params = options(None);
        params["svgSizing"] = invalid;
        assert!(session.execute("document.open", &params).is_err());
        assert_eq!(session.docs.len(), tabs);
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), 96.0);
    }
    for params in [json!(null), json!({"svgSizing": null})] {
        super::open_bytes_with(&mut session, "sizing.svg", source, None, &params).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), 72.0);
    }
}

/// Templates use the selected SVG scale and carry it into later saves, without overwriting
/// the template. A failed read leaves the current document and its sizing unchanged.
#[test]
fn svg_templates_follow_the_sizing_preference_and_keep_it_for_save_as() {
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let folder = Folder::new("template-sizing");
    let template = folder.file("template.svg");
    std::fs::write(&template, source).unwrap();
    for standard in [false, true] {
        let mut session = Session::new();
        session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": standard})).unwrap();
        session.execute("file.newFromTemplate", &json!({"path": template})).unwrap();
        let state = session.doc().unwrap();
        let rect = state.doc.artboards[0].rect;
        assert_eq!(rect.width(), if standard { 72.0 } else { 96.0 });
        assert!(state.path.is_none(), "a template opens as an untitled document");
        let uid = state.uid;
        let tabs = session.docs.len();
        let broken = json!({"name": "broken.svg", "dataBase64": vectorcraft_format::base64_encode(b"<svg")});
        assert!(session.execute("file.newFromTemplate", &broken).is_err());
        assert_eq!(session.docs.len(), tabs);
        assert_eq!(session.doc().unwrap().uid, uid);
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect, rect);
        let saved = folder.file(if standard { "standard.svg" } else { "legacy.svg" });
        session.execute("file.saveAs", &json!({"path": saved})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("document.open", &json!({"path": saved, "svgSizing": if standard { "standard" } else { "legacy" }})).unwrap();
        assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
        assert_eq!(std::fs::read(&template).unwrap(), source);
    }
}

#[test]
fn standard_svg_open_keeps_preserved_editing_document_size() {
    let folder = Folder::new("native-sizing");
    let path = folder.file("native.svg");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
    source.execute("document.save", &json!({"path": path, "svg": {"preserveEditing": true}})).unwrap();
    let mut opened = Session::new();
    let result = opened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], true, "{result}");
    assert_eq!(opened.doc().unwrap().doc.artboards[0].rect.width(), 96.0);
    // Turning Preserve Editing off must use physical dimensions despite the old saved true.
    let rect = opened.doc().unwrap().doc.artboards[0].rect;
    opened.execute("document.save", &json!({"svg": {"preserveEditing": false}})).unwrap();
    let mut reopened = Session::new();
    let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
}

#[test]
fn pathless_standard_svg_save_as_keeps_geometry_on_reopen() {
    let folder = Folder::new("pathless-save-sizing");
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let mut session = Session::new();
    session
        .execute(
            "document.open",
            &json!({"name": "source.svg", "dataBase64": vectorcraft_format::base64_encode(source.as_bytes()), "svgSizing": "standard"}),
        )
        .unwrap();
    let state = session.doc().unwrap();
    let rect = state.doc.artboards[0].rect;
    assert_eq!(rect.width(), 72.0);
    assert!(state.path.is_none() && state.save_options.is_empty(), "Open leaves the untitled document's native Save options alone");
    let native = session.execute("document.save", &json!({})).unwrap();
    assert_eq!(native["format"], "vectorcraft", "{native}");
    let path = folder.file("saved.svg");
    session.execute("file.saveAs", &json!({"path": path, "svg": {"decimals": 2}})).unwrap();
    let mut reopened = Session::new();
    let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
}

/// Ordinary Save writes Standard's converted size in points; repeated opens and Reverts
/// keep that physical size. Legacy continues to save and reopen bare numbers unchanged.
#[test]
fn svg_open_revert_and_ordinary_save_keep_the_chosen_sizing() {
    let folder = Folder::new("save-sizing");
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for extension in ["svg", "svgz"] {
        for (mode, width, saved_width) in [("standard", 72.0, "72pt"), ("legacy", 96.0, "96")] {
            let path = folder.file(&format!("{mode}.{extension}"));
            let bytes = if extension == "svgz" { vectorcraft_svg::compress(source) } else { source.as_bytes().to_vec() };
            std::fs::write(&path, bytes).unwrap();
            for params in [json!({"svg": {"decimals": 2}}), json!({}), json!({"svg": {"decimals": 3}})] {
                let mut session = Session::new();
                let result = session.execute("document.open", &json!({"path": path, "svgSizing": mode})).unwrap();
                assert_eq!(result["restored"], false, "{result}");
                assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
                // Changing the global choice must not change this tab's Revert sizing.
                session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": mode == "legacy"})).unwrap();
                // Revert twice before Save also checks that replacement retains the tab's choice.
                for _ in 0..2 {
                    session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                    assert!(session.doc().unwrap().is_dirty());
                    session.execute("file.revert", &json!({})).unwrap();
                    assert!(!session.doc().unwrap().is_dirty());
                    assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
                }
                session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                session.execute("document.save", &params).unwrap();
                let bytes = std::fs::read(&path).unwrap();
                assert_eq!(vectorcraft_svg::is_svgz(&bytes), extension == "svgz");
                let text = vectorcraft_svg::text_of(&bytes).unwrap();
                assert!(text.contains(&format!("width=\"{saved_width}\"")), "{text}");
            }
            // An explicit px request still writes bare numbers, including after Standard Open.
            let mut session = Session::new();
            session.execute("document.open", &json!({"path": path, "svgSizing": mode})).unwrap();
            session.execute("document.save", &json!({"svg": {"decimals": 2, "units": "px"}})).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(vectorcraft_svg::is_svgz(&bytes), extension == "svgz");
            let text = vectorcraft_svg::text_of(&bytes).unwrap();
            assert!(text.contains(&format!("width=\"{width}\"")), "{text}");
        }
    }
}

#[test]
fn standard_svg_save_copy_and_save_as_keep_geometry_on_reopen() {
    let folder = Folder::new("save-variants-sizing");
    let source = folder.file("source.svg");
    std::fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#).unwrap();
    let mut session = Session::new();
    let result = session.execute("document.open", &json!({"path": source, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    let rect = session.doc().unwrap().doc.artboards[0].rect;
    assert_eq!(rect.width(), 72.0);
    for (command, name) in [("file.saveCopy", "copy.svgz"), ("file.saveAs", "renamed.svg")] {
        let path = folder.file(name);
        session.execute(command, &json!({"path": path, "svg": {"decimals": 2}, "useRememberedOptions": false})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(vectorcraft_svg::is_svgz(&bytes), name.ends_with(".svgz"));
        let mut reopened = Session::new();
        let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
        assert_eq!(result["restored"], false, "{result}");
        assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
    }
}

#[test]
fn standard_svg_preserve_editing_saves_keep_external_size() {
    let folder = Folder::new("preserve-editing-sizing");
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for extension in ["svg", "svgz"] {
        for command in ["document.save", "file.saveAs", "file.saveCopy"] {
            for pathless in [false, true] {
                let input = folder.file(&format!("source-{command}.{extension}"));
                let bytes = if extension == "svgz" { vectorcraft_svg::compress(std::str::from_utf8(source).unwrap()) } else { source.to_vec() };
                std::fs::write(&input, &bytes).unwrap();
                let mut session = Session::new();
                let open = if pathless {
                    json!({"name": input, "dataBase64": vectorcraft_format::base64_encode(&bytes), "svgSizing": "standard"})
                } else {
                    json!({"path": input, "svgSizing": "standard"})
                };
                session.execute("document.open", &open).unwrap();
                let rect = session.doc().unwrap().doc.artboards[0].rect;
                let path = folder.file(&format!("saved-{command}.{extension}"));
                for options in [json!({"preserveEditing": true}), json!({}), json!({"preserveEditing": true})] {
                    session.execute(command, &json!({"path": path, "svg": options})).unwrap();
                    let bytes = std::fs::read(&path).unwrap();
                    let text = vectorcraft_svg::text_of(&bytes).unwrap();
                    let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
                        &text,
                        &Default::default(),
                        &Default::default(),
                        vectorcraft_svg::ImportSizing::Standard,
                    )
                    .unwrap();
                    assert_eq!(external.artboards[0].rect, rect, "{command}, pathless={pathless}: {text}");
                }
                let mut replay = Session::new();
                for (recorded, params) in &session.journal {
                    replay.execute(recorded, params).unwrap();
                }
                assert_eq!(replay.doc().unwrap().doc.artboards[0].rect, rect);
            }
        }
    }
}

#[test]
fn restored_svg_preserve_editing_keeps_external_size_without_a_source_path() {
    let folder = Folder::new("restored-pathless-sizing");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
    source.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
    let saved = source.execute("document.save", &json!({"format": "svg", "svg": {"preserveEditing": true}})).unwrap();
    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
        let mut session = Session::new();
        let opened =
            session.execute("document.open", &json!({"name": "source.svg", "dataBase64": saved["dataBase64"], "svgSizing": "standard"})).unwrap();
        assert_eq!(opened["restored"], true);
        let rect = session.doc().unwrap().doc.artboards[0].rect;
        let path = folder.file(&format!("{command}.svg"));
        session.execute(command, &json!({"path": path, "svg": {"preserveEditing": true}})).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let external = vectorcraft_svg::import(&text).unwrap();
        assert_eq!(external.artboards[0].rect, rect, "{command}: {text}");
    }
}

/// Closing and reopening editing data must retain the external root size, even when
/// the native ruler units are pixels or the file has no source path.
#[test]
fn restored_svg_root_sizing_survives_reopen_save_and_revert() {
    let folder = Folder::new("restored-root-sizing");
    for physical in [false, true] {
        for extension in ["svg", "svgz"] {
            let input = folder.file(&format!("source-{physical}.{extension}"));
            let mut source = Session::new();
            if physical {
                let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
                source
                    .execute(
                        "document.open",
                        &json!({"name": "plain.svg", "dataBase64": vectorcraft_format::base64_encode(svg), "svgSizing": "standard"}),
                    )
                    .unwrap();
            } else {
                source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
                source.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
            }
            source.execute("document.save", &json!({"path": input, "svg": {"preserveEditing": true}})).unwrap();
            let bytes = std::fs::read(&input).unwrap();
            for sizing in ["legacy", "standard"] {
                for pathless in [false, true] {
                    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
                        let mut session = Session::new();
                        let params = if pathless {
                            json!({"name": input, "dataBase64": vectorcraft_format::base64_encode(&bytes), "svgSizing": sizing})
                        } else {
                            json!({"path": input, "svgSizing": sizing})
                        };
                        let result = session.execute("document.open", &params).unwrap();
                        assert_eq!(result["restored"], true);
                        let rect = session.doc().unwrap().doc.artboards[0].rect;
                        let path = folder.file(&format!("saved.{extension}"));
                        let save = json!({"path": path, "svg": {"preserveEditing": true}});
                        // Invalid output settings must not discard the source sizing.
                        assert!(session.execute(command, &json!({"path": path, "svg": {"units": "invalid"}})).is_err());
                        for _ in 0..2 {
                            session.execute(command, &save).unwrap();
                            let output = std::fs::read(&path).unwrap();
                            let text = vectorcraft_svg::text_of(&output).unwrap();
                            let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
                                &text,
                                &Default::default(),
                                &Default::default(),
                                if physical { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy },
                            )
                            .unwrap();
                            assert_eq!(external.artboards[0].rect, rect, "physical={physical}, {command}, pathless={pathless}");
                            if !pathless && command != "file.saveCopy" {
                                session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                                session.execute("file.revert", &json!({})).unwrap();
                            }
                        }
                        // Explicit sizing choices still win over the retained root size.
                        session.execute(command, &json!({"path": path, "svg": {"units": "px"}})).unwrap();
                        let output = std::fs::read(&path).unwrap();
                        assert!(vectorcraft_svg::text_of(&output).unwrap().contains(&format!("width=\"{}\"", rect.width())));
                        session.execute(command, &json!({"path": path, "svg": {"responsive": true}})).unwrap();
                        let output = std::fs::read(&path).unwrap();
                        let text = vectorcraft_svg::text_of(&output).unwrap();
                        let root = text.split_once("<svg ").unwrap().1.split_once('>').unwrap().0;
                        assert!(!root.contains("width="), "{root}");
                    }
                }
            }
        }
    }
}

#[test]
fn damaged_svg_editing_data_does_not_set_restored_root_sizing() {
    let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48pt">
        <metadata><vc:document xmlns:vc="urn:vectorcraft:editing">YnJva2Vu</vc:document></metadata>
        <rect width="96" height="48"/></svg>"#;
    let mut session = Session::new();
    let result = session.execute("document.open", &json!({"name": "damaged.svg", "dataBase64": vectorcraft_format::base64_encode(text)})).unwrap();
    assert_eq!(result["restored"], false);
    let st = session.doc().unwrap();
    assert!(!st.svg_open_restored && !st.svg_open_physical);
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Pixels);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("editing"))));
}

/// Explicit Document sizing must survive remembered point defaults and all option forms.
#[test]
fn standard_svg_explicit_document_units_override_physical_defaults() {
    let folder = Folder::new("explicit-document-sizing");
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
        for option_form in ["svg", "options", "flat"] {
            let mut session = Session::new();
            session
                .execute(
                    "document.open",
                    &json!({"name": "source.svg", "dataBase64": vectorcraft_format::base64_encode(source), "svgSizing": "standard"}),
                )
                .unwrap();
            let rect = session.doc().unwrap().doc.artboards[0].rect;
            let path = folder.file("saved.svg");
            // Seed physical output so Document must override both the default and memory.
            session.execute(command, &json!({"path": path, "svg": {"units": "pt"}})).unwrap();
            for units in ["invalid", "document", "pt"] {
                let opts = json!({"units": units, "preserveEditing": true});
                let mut params = json!({"path": path});
                if option_form == "flat" {
                    params.as_object_mut().unwrap().extend(opts.as_object().unwrap().clone());
                } else {
                    params[option_form] = opts;
                }
                if units == "invalid" {
                    let previous = std::fs::read(&path).unwrap();
                    assert!(session.execute(command, &params).is_err());
                    assert_eq!(std::fs::read(&path).unwrap(), previous);
                } else {
                    session.execute(command, &params).unwrap();
                    let svg = std::fs::read_to_string(&path).unwrap();
                    let external = vectorcraft_svg::import(&svg).unwrap();
                    assert_eq!(external.artboards[0].rect, rect, "{command}, {option_form}: {svg}");
                    assert_eq!(vectorcraft_svg::editing(&svg).unwrap().physical_size, units == "pt");
                }
            }
        }
    }
}

/// A fresh folder for one test (removed when dropped).
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-svgimport-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("img")).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(w, h, image::Rgba([230, 20, 20, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// An SVG linking to `img/photo.png` (here) and `img/gone.png` (missing).
fn write_svg(dir: &Folder) -> String {
    std::fs::write(dir.file("img/photo.png"), png(300, 200)).unwrap();
    // A time the link keeps: older than the file system's time step.
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(dir.file("img/photo.png")).unwrap().set_modified(old).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="300">
        <image xlink:href="img/photo.png" x="10" y="10" width="150" height="100"/>
        <image href="img/gone.png" x="200" y="10" width="100" height="100"/></svg>"#;
    let path = dir.file("art.svg");
    std::fs::write(&path, svg).unwrap();
    path
}

fn images(s: &Session) -> Vec<ImageObject> {
    let mut out = vec![];
    s.documents()[s.active_index().unwrap()].doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            out.push((**im).clone());
        }
    });
    out
}

#[test]
fn opening_an_svg_links_its_images_from_its_folder() {
    let dir = Folder::new("open");
    let path = write_svg(&dir);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("gone.png")), "{r}");
    let missing = r["missingLinks"].as_array().unwrap();
    assert_eq!(missing.len(), 1, "{r}");
    assert_eq!(missing[0]["name"], "gone.png");
    assert_eq!(r["modifiedLinks"], json!([]));
    let ims = images(&s);
    assert_eq!(ims.len(), 2);
    let photo = ims[0].link.as_ref().unwrap();
    assert_eq!(PathBuf::from(&photo.path), PathBuf::from(dir.file("img/photo.png")));
    assert!(photo.modified.is_some() && photo.hash.is_some(), "{photo:?}");
    assert_eq!((ims[0].width, ims[0].height), (300, 200));
    // Links reports the found file as it is, the missing one as missing.
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["missing"].as_u64(), c["modified"].as_u64()), (Some(1), Some(0)), "{c}");
    // Once the file is there, Update Links reads it into the placeholder's box.
    std::fs::write(dir.file("img/gone.png"), png(50, 50)).unwrap();
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(r["updated"].as_array().unwrap().len(), 1, "{r}");
    let gone = &images(&s)[1];
    assert_eq!((gone.width, gone.height), (50, 50));
    let b = gone.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    assert!((b.x0 - 200.0).abs() < 1e-6 && (b.width() - 100.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn finish_read_retries_links_and_text_layout_after_cancellation() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    use vectorcraft_doc::cancel::{self, CancelToken};

    let dir = Folder::new("retry-finish-read");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <image href="img/photo.png" width="150" height="100"/>
        <text x="10" y="130">Hello</text>
        </svg>"#;
    let settings = ColorSettings { ask_missing_open: true, ..Default::default() };
    let mut file = cms::with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        read_for_open_asking("art.svg", svg, Some(dir.file("art.svg")), &json!({}), true, false, true).unwrap()
    });
    assert!(file.read_left());
    std::fs::write(dir.file("img/photo.png"), png(300, 200)).unwrap();
    let state = |file: &ReadFile| {
        let (mut linked, mut laid_out) = (false, false);
        file.document().walk(|n| match &n.kind {
            NodeKind::Image(im) => linked |= im.link.as_ref().is_some_and(|l| l.hash.is_some()),
            NodeKind::Text(t) => laid_out |= t.cached_bounds.is_some(),
            _ => {}
        });
        (linked, laid_out)
    };
    let token = CancelToken::new();
    token.cancel();
    assert!(matches!(cancel::scope(&token, None, || file.finish_read()), Err(crate::EngineError::Cancelled)));
    assert_eq!(state(&file), (false, false));
    file.finish_read().unwrap();
    assert_eq!(state(&file), (true, true));
    assert!(!file.read_left());
}

#[test]
fn placing_an_svg_reads_its_linked_images() {
    let dir = Folder::new("place");
    let path = write_svg(&dir);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path})).unwrap();
    let ims = images(&s);
    assert_eq!(ims.len(), 2);
    assert!(ims.iter().all(|im| im.link.is_some()));
    let doc = &s.documents()[s.active_index().unwrap()].doc;
    assert!(!doc.images[&ims[0].key].is_proxy(), "the file's pixels");
}

#[test]
fn placing_an_svg_ignores_display_none_elements_for_bounds() {
    let dir = Folder::new("place_display_none");
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200" width="100" height="200">
  <defs>
    <rect id="chip" width="20" height="20" fill="green"/>
    <clipPath id="huge-clip">
      <rect x="0" y="0" width="1000" height="1000"/>
    </clipPath>
  </defs>
  <rect width="100" height="200" fill="red"/>
  <use href="#chip" x="10" y="10"/>
  <rect x="0" y="900" width="600" height="400" fill="blue" style="display:none"/>
  <g>
    <rect x="500" y="0" width="300" height="300" fill="yellow" display="none"/>
  </g>
  <g clip-path="url(#huge-clip)">
    <rect x="0" y="0" width="1000" height="1000" fill="purple" style="display:none"/>
  </g>
</svg>"##;
    let path = dir.file("hid.svg");
    std::fs::write(&path, svg).unwrap();

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 2000, "height": 2000})).unwrap();
    let info = s.execute("file.place.info", &json!({"path": path})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path})).unwrap();

    assert!((info["width"].as_f64().unwrap() - 100.0).abs() < 1e-3, "{info}");
    assert!((info["height"].as_f64().unwrap() - 200.0).abs() < 1e-3, "{info}");
    assert!((placed["width"].as_f64().unwrap() - 100.0).abs() < 1e-3, "{placed}");
    assert!((placed["height"].as_f64().unwrap() - 200.0).abs() < 1e-3, "{placed}");

    // Fitting into a rect sizes the visible art to the rect rather than shrinking it for hidden art.
    let fitted = s.execute("file.place", &json!({"path": path, "rect": [0, 0, 50, 100]})).unwrap();
    assert!((fitted["width"].as_f64().unwrap() - 50.0).abs() < 1e-3, "{fitted}");
    assert!((fitted["height"].as_f64().unwrap() - 100.0).abs() < 1e-3, "{fitted}");

    // `crop: "crop"` still frames the placed art by its viewBox.
    let cropped = s.execute("file.place", &json!({"path": path, "crop": "crop"})).unwrap();
    assert!((cropped["width"].as_f64().unwrap() - 100.0).abs() < 1e-3, "{cropped}");
    assert!((cropped["height"].as_f64().unwrap() - 200.0).abs() < 1e-3, "{cropped}");
}
