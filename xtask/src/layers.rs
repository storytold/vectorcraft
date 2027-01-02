//! Dependency layering rules (plan/architecture.md §3).
//!
//! The rule engine works on a small, metadata-independent model so it can be
//! unit-tested; `from_metadata` builds that model from `cargo metadata`.

use serde_json::Value;

/// Where a workspace crate sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Regular layered crate.
    Layer(u8),
    /// Layer 0, and additionally may depend on no workspace crate at all.
    Standalone,
    /// Test tooling: may depend on anything up to L5 (it sits at L6 for rule
    /// purposes); other crates may use it only as a dev-dependency.
    Testkit,
    /// Binaries and build tooling: exempt from the rules.
    Exempt,
}

impl Class {
    fn layer(self) -> Option<u8> {
        match self {
            Class::Layer(l) => Some(l),
            Class::Standalone => Some(0),
            Class::Testkit => Some(6),
            Class::Exempt => None,
        }
    }
}

/// The layering table. Names are package names without the `vectorcraft-`
/// prefix.
pub const TABLE: &[(&str, Class)] = &[
    ("geom", Class::Layer(0)),
    ("color", Class::Layer(0)),
    ("doc", Class::Layer(1)),
    ("pathops", Class::Layer(2)),
    ("brush", Class::Layer(2)),
    ("trace", Class::Layer(2)),
    ("text", Class::Layer(2)),
    ("effects", Class::Layer(2)),
    ("three-d", Class::Layer(2)),
    ("render", Class::Layer(3)),
    ("svg", Class::Layer(3)),
    ("pdf", Class::Layer(3)),
    ("format", Class::Layer(3)),
    ("tools", Class::Layer(4)),
    ("engine", Class::Layer(5)),
    ("ui-egui", Class::Layer(6)),
    ("mcp", Class::Layer(6)),
    ("testkit", Class::Testkit),
    // L7 apps and tooling
    ("vectorcraft", Class::Exempt),
    ("cli", Class::Exempt),
    ("web", Class::Exempt),
    ("xtask", Class::Exempt),
    // Crates added later (append-only).
    ("cad", Class::Layer(3)),
    ("eps", Class::Layer(3)),
    ("metafile", Class::Layer(3)),
    ("plugins", Class::Layer(2)),
    ("affinity", Class::Standalone),
    ("freehand", Class::Standalone),
    ("scriptcheck", Class::Standalone),
    ("js", Class::Standalone),
    ("apischema", Class::Standalone),
    ("plugin-worker", Class::Exempt),
    ("thumbnail-handler", Class::Exempt),
    ("ql", Class::Exempt),
    ("cut", Class::Layer(3)),
    ("quicklook", Class::Layer(4)),
    ("overlay-gpu", Class::Layer(6)),
    ("engine-test-support", Class::Testkit),
    ("engine-tests-draw", Class::Testkit),
    ("engine-tests-paint", Class::Testkit),
    ("engine-tests-files", Class::Testkit),
    ("engine-tests-session", Class::Testkit),
    ("ui-egui-tests-canvas", Class::Testkit),
    ("ui-egui-tests-dialogs", Class::Testkit),
    ("ui-egui-tests-panels", Class::Testkit),
    ("eps-read", Class::Layer(3)),
    ("zip", Class::Layer(1)),
    ("font", Class::Layer(4)),
    ("ui-dialogs", Class::Layer(6)),
    ("engine-base", Class::Layer(2)),
    ("engine-art", Class::Layer(3)),
    ("graph", Class::Layer(4)),
    ("script", Class::Layer(4)),
    ("import", Class::Layer(4)),
    ("addons", Class::Layer(4)),
    ("flatten", Class::Layer(4)),
    ("text-import", Class::Layer(4)),
    ("testkit-core", Class::Testkit),
    ("label-print", Class::Layer(3)),
];

/// Explicit orderings *within* a layer (earlier may be used by later).
/// The L0 foundation is a small chain: `raster` builds on `color` and
/// `geom`, which the §3 diagram draws on one line. The GPU backend (`gpu`)
/// reuses the CPU reference (`compose`) for LUTs and parity tests. EPS previews use the renderer's
/// TIFF writer and open Windows metafile previews. Live effects run effect plug-ins.
pub const INTRA_LAYER_ORDER: &[&[&str]] = &[
    &["geom", "color"],
    &["pathops", "effects"],
    &["pathops", "trace"],
    &["text", "effects"],
    // The EPS writer checks what it writes against the reader, and exports the reader's functions.
    &["render", "eps-read", "eps"],
    // SVG import sizes its element limit from the installed memory the renderer reads (#10165).
    &["render", "svg"],
    // Flat exports write CMYK images in the colors the renderer shows.
    &["render", "metafile"],
    &["render", "cad"],
    &["metafile", "eps-read"],
    // The pictures in a Word document are read as image files are.
    &["import", "text-import"],
    // Non-native art in Illustrator editing data is a PDF, drawn by the PDF importer.
    &["pdf", "eps-read", "eps"],
    &["plugins", "effects"],
    &["three-d", "effects"],
    // Inflate cuts its surface's grid cells to the shape with Pathfinder's booleans.
    &["pathops", "three-d"],
    // Outline Object on an image's fill or stroke follows the outline Image Trace makes of its
    // opaque area.
    &["trace", "effects"],
    // The copies and tiles of a brush are placed by the box of its art, whose type is laid out first.
    &["text", "brush"],
    // Preview bounds hold the brush art in a Rasterize image.
    &["brush", "effects"],
    // Remove Background and color masks read an image's pixels, Random Fill finds the series of a graph, and
    // Trim at Crossings plans its cut with the tool's geometry.
    &["import", "addons"],
    &["graph", "addons"],
    &["tools", "addons"],
    // Placed art is moved with the tools' transforms, and an image whose plates are renamed gets a
    // new preview.
    &["tools", "flatten"],
    &["import", "flatten"],
    // Dialogs that reach the app through a trait, which the egui front end implements.
    &["ui-dialogs", "ui-egui"],
    // The crates of the interface tests that need only its public items.
    &["ui-egui", "ui-egui-tests-canvas"],
    &["ui-egui", "ui-egui-tests-dialogs"],
    &["ui-egui", "ui-egui-tests-panels"],
];

fn intra_layer_allowed(from: &str, to: &str) -> bool {
    let (from, to) = (short_name(from), short_name(to));
    INTRA_LAYER_ORDER.iter().any(|chain| match (chain.iter().position(|n| *n == from), chain.iter().position(|n| *n == to)) {
        (Some(f), Some(t)) => t < f,
        _ => false,
    })
}

/// External crates that constitute a UI toolkit / windowing dependency.
/// Entries ending in `*` are prefixes.
pub const UI_CRATES: &[&str] = &["egui", "eframe", "winit", "egui_kittest", "craft-ui", "craft-keymap", "rfd", "bevy*"];

/// First layer allowed to use UI crates.
pub const UI_MIN_LAYER: u8 = 6;

pub fn short_name(pkg: &str) -> &str {
    pkg.strip_prefix("vectorcraft-").unwrap_or(pkg)
}

pub fn classify(pkg: &str) -> Option<Class> {
    let s = short_name(pkg);
    TABLE.iter().find(|(n, _)| *n == s).map(|(_, c)| *c)
}

fn is_ui_crate(name: &str) -> bool {
    UI_CRATES.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == *p,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
}

#[derive(Debug, Clone)]
pub struct Dep {
    pub name: String,
    pub kind: DepKind,
    /// `true` if the dependency is a workspace member.
    pub workspace: bool,
}

#[derive(Debug, Clone)]
pub struct Crate {
    pub name: String,
    pub deps: Vec<Dep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    Unregistered { krate: String },
    Upward { krate: String, dep: String, from: u8, to: u8, kind: DepKind },
    StandaloneHasWorkspaceDep { krate: String, dep: String },
    TestkitAsNormalDep { krate: String, dep: String },
    UiBelowL6 { krate: String, dep: String, layer: u8 },
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Violation::Unregistered { krate } => {
                write!(f, "{krate}: unknown workspace crate; register it in xtask/src/layers.rs TABLE (see plan/architecture.md §3)")
            }
            Violation::Upward { krate, dep, from, to, kind } => {
                write!(f, "{krate} (L{from}) -> {dep} (L{to}) [{kind:?}]: may only depend on strictly lower layers")
            }
            Violation::StandaloneHasWorkspaceDep { krate, dep } => {
                write!(f, "{krate}: standalone crate must not depend on workspace crate {dep}")
            }
            Violation::TestkitAsNormalDep { krate, dep } => {
                write!(f, "{krate}: {dep} may only be a dev-dependency")
            }
            Violation::UiBelowL6 { krate, dep, layer } => {
                write!(f, "{krate} (L{layer}) depends on UI crate `{dep}`; UI toolkits are only allowed in L6+")
            }
        }
    }
}

/// Check all rules. Returns violations sorted for stable output.
pub fn check(crates: &[Crate]) -> Vec<Violation> {
    let mut out = Vec::new();
    for c in crates {
        let Some(class) = classify(&c.name) else {
            out.push(Violation::Unregistered { krate: c.name.clone() });
            continue;
        };
        if class == Class::Exempt {
            continue;
        }
        let layer = class.layer().unwrap_or(0);
        for d in &c.deps {
            // Self dev-dependencies (e.g. to enable features in tests) are fine.
            if d.name == c.name {
                continue;
            }
            if d.workspace {
                if class == Class::Standalone {
                    out.push(Violation::StandaloneHasWorkspaceDep { krate: c.name.clone(), dep: d.name.clone() });
                    continue;
                }
                // The testkit exports the helpers of the testkit that does not need the engine.
                let on_core = (short_name(&c.name), short_name(&d.name), d.kind) == ("testkit", "testkit-core", DepKind::Normal);
                match classify(&d.name) {
                    // Unregistered deps are reported on their own entry.
                    None => {}
                    Some(Class::Testkit) if d.kind != DepKind::Dev && !on_core => {
                        out.push(Violation::TestkitAsNormalDep { krate: c.name.clone(), dep: d.name.clone() });
                    }
                    // The testkit as a dev-dependency is how tests use it.
                    Some(Class::Testkit) => {}
                    Some(dc) => {
                        let to = dc.layer().unwrap_or(u8::MAX);
                        if to >= layer && !(to == layer && intra_layer_allowed(&c.name, &d.name)) {
                            out.push(Violation::Upward {
                                krate: c.name.clone(),
                                dep: d.name.clone(),
                                from: layer,
                                to: if to == u8::MAX { 7 } else { to },
                                kind: d.kind,
                            });
                        }
                    }
                }
            } else if layer < UI_MIN_LAYER && is_ui_crate(&d.name) {
                out.push(Violation::UiBelowL6 { krate: c.name.clone(), dep: d.name.clone(), layer });
            }
        }
    }
    out.sort_by_key(|v| v.to_string());
    out.dedup();
    out
}

/// Build the model from `cargo metadata --format-version 1 --no-deps`.
pub fn from_metadata(meta: &Value) -> Result<Vec<Crate>, String> {
    let pkgs = meta["packages"].as_array().ok_or("metadata: no packages array")?;
    let members: Vec<&str> = pkgs.iter().filter_map(|p| p["name"].as_str()).collect();
    let mut out = Vec::new();
    for p in pkgs {
        let name = p["name"].as_str().ok_or("package without name")?.to_owned();
        let mut deps = Vec::new();
        for d in p["dependencies"].as_array().into_iter().flatten() {
            let dname = d["name"].as_str().unwrap_or_default().to_owned();
            let kind = match d["kind"].as_str() {
                Some("dev") => DepKind::Dev,
                Some("build") => DepKind::Build,
                _ => DepKind::Normal,
            };
            let workspace = members.contains(&dname.as_str()) || d["path"].is_string();
            deps.push(Dep { name: dname, kind, workspace });
        }
        out.push(Crate { name, deps });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The interface crate and the feature of it that holds the harness of its tests. The crate's own
/// tests have the harness without the feature.
pub const HARNESS: (&str, &str) = ("vectorcraft-ui-egui", "testing");

/// Reports production paths to either UI harness in `cargo metadata --no-deps` output.
pub fn harness_in_a_product(meta: &Value) -> Result<Vec<String>, String> {
    let (app, feature) = HARNESS;
    let dialogs = "vectorcraft-ui-dialogs";
    let harness_crates = [app, dialogs];
    let texts = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect() };
    let mut out = Vec::new();
    for p in meta["packages"].as_array().ok_or("metadata: no packages array")? {
        let name = p["name"].as_str().ok_or("package without name")?;
        for d in p["dependencies"].as_array().into_iter().flatten() {
            let Some(krate) = d["name"].as_str().filter(|name| harness_crates.contains(name)) else { continue };
            if d["kind"] != "dev" && texts(&d["features"]).iter().any(|f| f == feature) {
                out.push(format!("{name}: only a dev-dependency may turn on the feature `{feature}` of {krate}, which is for tests"));
            }
            let dep = d["rename"].as_str().unwrap_or(krate);
            for (own, list) in p["features"].as_object().into_iter().flatten() {
                if name == app && own == feature && krate == dialogs {
                    continue;
                }
                if texts(list).iter().any(|f| *f == format!("{dep}/{feature}") || *f == format!("{dep}?/{feature}")) {
                    out.push(format!("{name}: its feature `{own}` turns on the feature `{feature}` of {krate}, which is for tests"));
                }
            }
        }
        if harness_crates.contains(&name) {
            for (own, list) in p["features"].as_object().into_iter().flatten() {
                if texts(list).iter().any(|f| f == feature) {
                    out.push(format!("{name}: its feature `{own}` turns on its feature `{feature}`, which is for tests"));
                }
            }
        }
    }
    Ok(out)
}

pub fn describe(class: Option<Class>) -> String {
    match class {
        Some(Class::Layer(l)) => format!("L{l}"),
        Some(Class::Standalone) => "L0 standalone".into(),
        Some(Class::Testkit) => "testkit".into(),
        Some(Class::Exempt) => "exempt".into(),
        None => "UNREGISTERED".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, deps: &[(&str, DepKind, bool)]) -> Crate {
        Crate { name: name.into(), deps: deps.iter().map(|(n, k, w)| Dep { name: (*n).into(), kind: *k, workspace: *w }).collect() }
    }
    use DepKind::*;

    #[test]
    fn clean_downward_graph_passes() {
        let g = [
            c("vectorcraft-geom", &[("kurbo", Normal, false)]),
            c("vectorcraft-doc", &[("vectorcraft-geom", Normal, true)]),
            c("vectorcraft-engine", &[("vectorcraft-doc", Normal, true), ("vectorcraft-testkit", Dev, true)]),
            c("vectorcraft-ui-egui", &[("vectorcraft-engine", Normal, true), ("egui", Normal, false)]),
            c("vectorcraft-cli", &[("vectorcraft-ui-egui", Normal, true)]),
        ];
        assert!(check(&g).is_empty(), "{:?}", check(&g));
    }

    #[test]
    fn upward_dependency_flagged() {
        let v = check(&[c("vectorcraft-doc", &[("vectorcraft-engine", Normal, true)])]);
        assert!(matches!(v[..], [Violation::Upward { from: 1, to: 5, .. }]));
    }

    #[test]
    fn sideways_dependency_flagged() {
        let v = check(&[c("vectorcraft-text", &[("vectorcraft-pathops", Normal, true)])]);
        assert!(matches!(v[..], [Violation::Upward { from: 2, to: 2, .. }]));
    }

    #[test]
    fn l0_foundation_chain_allowed_one_way() {
        assert!(check(&[c("vectorcraft-color", &[("vectorcraft-geom", Normal, true)])]).is_empty());
        let v = check(&[c("vectorcraft-geom", &[("vectorcraft-color", Normal, true)])]);
        assert!(matches!(v[..], [Violation::Upward { from: 0, to: 0, .. }]));
    }

    #[test]
    fn self_dev_dependency_ignored() {
        assert!(check(&[c("vectorcraft-doc", &[("vectorcraft-doc", Dev, true)])]).is_empty());
    }

    #[test]
    fn upward_dev_dependency_flagged() {
        let v = check(&[c("vectorcraft-geom", &[("vectorcraft-doc", Dev, true)])]);
        assert!(matches!(v[..], [Violation::Upward { kind: Dev, .. }]));
    }

    #[test]
    fn ui_crates_below_l6_flagged() {
        for dep in ["egui", "eframe", "winit", "egui_kittest", "craft-ui", "rfd", "bevy_ecs", "bevy"] {
            let v = check(&[c("vectorcraft-engine", &[(dep, Normal, false)])]);
            assert!(matches!(v[..], [Violation::UiBelowL6 { layer: 5, .. }]), "{dep}");
        }
        assert!(check(&[c("vectorcraft-engine", &[("egui_extras_not", Normal, false)])]).is_empty());
        assert!(check(&[c("vectorcraft-ui-egui", &[("craft-ui", Normal, false)])]).is_empty());
        assert!(check(&[c("vectorcraft-mcp", &[("winit", Normal, false)])]).is_empty());
    }

    #[test]
    fn unregistered_crate_is_error() {
        let v = check(&[c("vectorcraft-mystery", &[])]);
        assert!(matches!(&v[..], [Violation::Unregistered { krate }] if krate == "vectorcraft-mystery"));
        assert!(v[0].to_string().contains("register"));
    }

    #[test]
    fn testkit_only_as_dev_dependency() {
        let v = check(&[c("vectorcraft-render", &[("vectorcraft-testkit", Normal, true)])]);
        assert!(matches!(v[..], [Violation::TestkitAsNormalDep { .. }]));
        assert!(check(&[c("vectorcraft-render", &[("vectorcraft-testkit", Dev, true)])]).is_empty());
        let v = check(&[c("vectorcraft-render", &[("vectorcraft-testkit-core", Normal, true)])]);
        assert_eq!(
            v.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
            ["vectorcraft-render: vectorcraft-testkit-core may only be a dev-dependency"]
        );
        // Only the testkit builds on its part without the engine.
        assert!(check(&[c("vectorcraft-testkit", &[("vectorcraft-testkit-core", Normal, true)])]).is_empty());
        for (krate, kind) in [("vectorcraft-engine-test-support", Normal), ("vectorcraft-testkit", Build)] {
            let v = check(&[c(krate, &[("vectorcraft-testkit-core", kind, true)])]);
            assert!(matches!(v[..], [Violation::TestkitAsNormalDep { .. }]), "{krate} {kind:?}: {v:?}");
        }
        // testkit itself may use anything up to L5 but not L6 crates.
        assert!(check(&[c("vectorcraft-testkit", &[("vectorcraft-engine", Normal, true)])]).is_empty());
        assert!(!check(&[c("vectorcraft-testkit", &[("vectorcraft-ui-egui", Normal, true)])]).is_empty());
    }

    #[test]
    fn only_the_interfaces_test_crates_use_it_from_a_test_crate() {
        for area in ["canvas", "dialogs", "panels"] {
            assert!(check(&[c(&format!("vectorcraft-ui-egui-tests-{area}"), &[("vectorcraft-ui-egui", Dev, true)])]).is_empty(), "{area}");
        }
        assert!(!check(&[c("vectorcraft-engine-tests-draw", &[("vectorcraft-ui-egui", Dev, true)])]).is_empty());
    }

    #[test]
    fn only_a_dev_dependency_turns_the_harness_on() {
        let found = |name: &str, dep: &str, features: &str| {
            let meta = format!(r#"{{"packages":[{{"name":"{name}","dependencies":[{dep}],"features":{features}}}]}}"#);
            harness_in_a_product(&serde_json::from_str(&meta).unwrap()).unwrap()
        };
        for krate in ["vectorcraft-ui-egui", "vectorcraft-ui-dialogs"] {
            let dep = |kind: &str, features: &str| format!(r#"{{"name":"{krate}","kind":{kind},"rename":null,"features":[{features}]}}"#);
            assert_eq!(found("vectorcraft-ui-egui-tests-panels", &dep(r#""dev""#, r#""testing""#), "{}"), [""; 0]);
            assert_eq!(found("vectorcraft", &dep("null", r#""bundled-fonts""#), &format!(r#"{{"default":["{krate}/bundled-fonts"]}}"#)), [""; 0]);
            assert_eq!(found("vectorcraft", &dep(r#""dev""#, r#""testing""#), "{}"), [""; 0], "an app's own tests");
            let shown = format!("vectorcraft: only a dev-dependency may turn on the feature `testing` of {krate}, which is for tests");
            for kind in ["null", r#""build""#] {
                assert_eq!(found("vectorcraft", &dep(kind, r#""testing""#), "{}"), [shown.as_str()], "{kind}");
            }
            assert_eq!(found("vectorcraft-ui-egui-tests-panels", &dep("null", r#""testing""#), "{}").len(), 1, "a normal dependency");
            for suffix in ["/testing", "?/testing"] {
                let shown = format!("vectorcraft-web: its feature `full` turns on the feature `testing` of {krate}, which is for tests");
                let features = format!(r#"{{"full":["{krate}{suffix}"]}}"#);
                assert_eq!(found("vectorcraft-web", &dep("null", ""), &features), [shown], "{features}");
            }
            let renamed = format!(r#"{{"name":"{krate}","kind":null,"rename":"ui","features":[]}}"#);
            assert_eq!(found("vectorcraft-web", &renamed, r#"{"full":["ui/testing"]}"#).len(), 1, "the dependency under another name");
            let own = found(krate, "", r#"{"default":["interface-fonts","testing"],"testing":[]}"#);
            assert_eq!(own, [format!("{krate}: its feature `default` turns on its feature `testing`, which is for tests")]);
        }

        let dialogs = r#"{"name":"vectorcraft-ui-dialogs","kind":null,"rename":null,"features":[]}"#;
        assert!(found("vectorcraft-ui-egui", dialogs, r#"{"testing":["vectorcraft-ui-dialogs/testing"]}"#).is_empty());
        assert_eq!(
            found("vectorcraft-ui-egui", dialogs, r#"{"default":["vectorcraft-ui-dialogs/testing"]}"#),
            ["vectorcraft-ui-egui: its feature `default` turns on the feature `testing` of vectorcraft-ui-dialogs, which is for tests"],
        );
        assert_eq!(
            found("vectorcraft-web", dialogs, r#"{"testing":["vectorcraft-ui-dialogs/testing"]}"#),
            ["vectorcraft-web: its feature `testing` turns on the feature `testing` of vectorcraft-ui-dialogs, which is for tests"],
        );
    }

    #[test]
    fn apps_and_xtask_exempt() {
        for app in ["vectorcraft", "vectorcraft-cli", "vectorcraft-web", "xtask"] {
            assert!(check(&[c(app, &[("egui", Normal, false), ("vectorcraft-ui-egui", Normal, true)])]).is_empty());
        }
    }

    #[test]
    fn metadata_parsing() {
        let meta: Value = serde_json::from_str(
            r#"{"packages":[
                {"name":"vectorcraft-doc","dependencies":[
                    {"name":"vectorcraft-geom","kind":null,"path":"/x/crates/geom"},
                    {"name":"serde","kind":null},
                    {"name":"proptest","kind":"dev"}]},
                {"name":"vectorcraft-geom","dependencies":[]}
            ]}"#,
        )
        .unwrap();
        let g = from_metadata(&meta).unwrap();
        assert_eq!(g.len(), 2);
        let doc = g.iter().find(|c| c.name == "vectorcraft-doc").unwrap();
        assert!(doc.deps[0].workspace && !doc.deps[1].workspace);
        assert_eq!(doc.deps[2].kind, Dev);
        assert!(check(&g).is_empty());
    }
}
