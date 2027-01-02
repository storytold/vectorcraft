//! CSS classes on imported elements come back on export, beside the generated `cls-N` classes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_svg::{ExportOptions, Profile, Styling, export, import};

const SRC: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g id="grp" class="wrap  big"><rect id="r" class="hero hero cls-7" width="20" height="20" fill="red"/><circle id="c" r="5" fill="blue"/></g></svg>"#;

fn class_of(svg: &str, id: &str) -> Option<String> {
    let doc = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let n = doc.descendants().find(|n| n.attribute("id") == Some(id))?;
    n.attribute("class").map(str::to_string)
}

#[test]
fn imported_classes_survive_every_styling_with_generated_ones() {
    let doc = import(SRC).unwrap();
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::InternalCss, Styling::StyleEntities] {
        let out = export(&doc, &ExportOptions { styling, ..ExportOptions::default() });
        assert_eq!(class_of(&out, "grp").as_deref(), Some("wrap big"), "{styling:?}");
        let rect = class_of(&out, "r").unwrap();
        if styling == Styling::InternalCss {
            let classes: Vec<_> = rect.split_ascii_whitespace().collect();
            assert_eq!(classes.len(), 3);
            assert_eq!(&classes[..2], &["hero", "cls-7"]);
            assert!(out.contains(&format!(".{}{{", classes[2])), "{out}");
        } else {
            assert_eq!(rect, "hero cls-7");
        }
        if styling == Styling::InternalCss {
            let circle = class_of(&out, "c").unwrap();
            assert!(out.contains(&format!(".{circle}{{")), "{out}");
        } else {
            assert_eq!(class_of(&out, "c"), None);
        }
        // A second round trip changes nothing.
        let again = export(&import(&out).unwrap(), &ExportOptions { styling, ..ExportOptions::default() });
        assert_eq!(class_of(&again, "r"), Some(rect), "{styling:?}");
    }
}

#[test]
fn class_names_with_colons_slashes_and_no_break_spaces_are_kept() {
    let src = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect id=\"r\" class=\"hover:bg-blue w-1/2 a\u{a0}b\" width=\"5\" height=\"5\" fill=\"red\"/></svg>";
    let out = export(&import(src).unwrap(), &ExportOptions::default());
    assert_eq!(class_of(&out, "r").as_deref(), Some("hover:bg-blue w-1/2 a\u{a0}b"));
}

#[test]
fn live_text_keeps_its_classes_and_data() {
    let src = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text id="t" class="title big" data-role="head" x="10" y="30" font-size="20">Title</text><text class="note" x="100" y="30" font-size="20">Note</text></svg>"#;
    let doc = import(src).unwrap();
    let mut texts = vec![];
    doc.walk(|n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)) {
            let attrs = n.extras().attrs.clone().unwrap_or_default();
            texts.push((attrs.classes.clone(), attrs.data.clone()));
        }
    });
    let class = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
    assert_eq!(texts, [(class(&["title", "big"]), vec![("role".to_string(), "head".to_string())]), (class(&["note"]), vec![])]);
    // They are written on the text and come back again.
    let out = export(&import(&export(&doc, &ExportOptions::default())).unwrap(), &ExportOptions::default());
    assert_eq!(class_of(&out, "t").as_deref(), Some("title big"), "{out}");
}

/// Unique ids are written with a placeholder first. A class that looks like one stays as it is.
#[test]
fn unique_ids_leave_a_class_that_looks_like_their_placeholder() {
    let src = SRC.replace("hero hero cls-7", "u_vc_unique_-mark");
    let out = export(&import(&src).unwrap(), &ExportOptions { object_ids: vectorcraft_svg::ObjectIds::Unique, ..ExportOptions::default() });
    assert_eq!(out.matches("class=\"u_vc_unique_-mark\"").count(), 1, "{out}");
}

#[test]
fn the_tiny_profile_keeps_imported_classes() {
    let out = export(&import(SRC).unwrap(), &ExportOptions { profile: Profile::Tiny12, ..ExportOptions::default() });
    assert_eq!(class_of(&out, "grp").as_deref(), Some("wrap big"), "{out}");
    assert_eq!(class_of(&out, "r").as_deref(), Some("hero cls-7"), "{out}");
}

#[test]
fn presentation_roundtrip_keeps_user_classes_with_generated_suffixes() {
    let out = export(&import(&SRC.replace("hero hero cls-7", "hero-cls-7 cls-1")).unwrap(), &ExportOptions::default());
    let reopened = export(&import(&out).unwrap(), &ExportOptions::default());
    assert_eq!(class_of(&reopened, "r").as_deref(), Some("hero-cls-7 cls-1"));
}

#[test]
fn internal_css_keeps_user_classes_off_generated_selectors() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <rect id="faded" width="10" height="10" opacity=".5"/>
        <rect id="opaque" x="20" width="10" height="10"/>
    </svg>"#;
    let options = ExportOptions { styling: Styling::InternalCss, ..ExportOptions::default() };
    let mut doc = import(svg).unwrap();
    let baseline = export(&doc, &options);
    let generated = class_of(&baseline, "faded").unwrap();
    assert!(baseline.contains(&format!(".{generated}{{")), "{baseline}");
    let mut opaque_id = None;
    doc.walk(|node| {
        if node.name.as_deref() == Some("opaque") {
            opaque_id = Some(node.id);
        }
    });
    doc.node_mut(opaque_id.unwrap()).unwrap().extras_mut().attrs.get_or_insert_with(Default::default).classes.push(generated.clone());
    let out = export(&doc, &options);
    let faded = class_of(&out, "faded").unwrap();
    let opaque = class_of(&out, "opaque").unwrap();
    assert!(opaque.split_ascii_whitespace().any(|class| class == generated));
    assert!(!out.contains(&format!(".{generated}{{")), "{out}");
    assert!(out.contains(&format!(".{faded}{{")) && !opaque.split_ascii_whitespace().any(|class| class == faded), "{out}");
    let reopened = export(&import(&out).unwrap(), &ExportOptions::default());
    assert_eq!(class_of(&reopened, "opaque").as_deref(), Some(generated.as_str()));
    assert_eq!(class_of(&reopened, "faded"), None);
}
