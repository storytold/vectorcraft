use super::*;

/// The file with the option buttons of [`APP`].
const BAR: &str = PROPERTIES;

/// A module of the Properties panel in the dialogs' crate.
const DIALOG_PANEL: &str = "crates/ui-dialogs/src/panels/properties/graph.rs";

/// An app whose buttons all have their icons, a file after another.
const APP: &[(&str, &str)] = &[
    (DIALOG_PANEL, "pub const CLOSE: &str = \"file.close\";\nfn tilt(ui: &mut Ui) {\n    IconButton::new(IconId::new(\"layers\")).show(ui);\n}\n"),
    (
        ICONS_RS,
        r#"pub(crate) const ICONS: &[(&str, &str)] = &[
    ("file.close", "dc-close"),
    ("ui.find", "search"),
    ("effect:blur", "dc-blur"),
    ("effect:pathfinder.add", "fx-add"),
    ("effect:warp.arc", "fx-arc"),
    ("effect:addon.color.invert", "fx-invert"),
    ("effect:addon.color.halftone", "fx-halftone"),
    ("effect:addon.path.close", "fx-close"),
];
pub(crate) const SLOT_ICONS: &[(&str, usize, &str)] = &[("file.openRecent", MAX, "dc-recent")];
const COMMAND_DRAWINGS: &[(&str, &[u8])] = &[
    ("dc-blur", include_bytes!("../../../../assets/icons/dc-blur.svg")),
    ("dc-close", include_bytes!("../../../../assets/icons/dc-close.svg")),
    ("dc-recent", include_bytes!("../../../../assets/icons/dc-recent.svg")),
];
const MAX: usize = 1;
"#,
    ),
    (
        ENGINE,
        r#"pub const ALIASES: &[(&str, &str)] = &[("file.shut", "file.close")];
fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("file.close", "Close", ["File"], None, "{}", ok, run),
        cmd!("file.shut", "Close", [], None, "{}", ok, run),
        cmd!("file.openRecent1", "Open Recent File 1", [], None, "{}", ok, run),
        cmd!("doc.addNote", "Add Note", [], None, "{text}", ok, run),
        cmd!(query "doc.notes", "Notes", [], None, "{}", ok, run),
    ]
}
"#,
    ),
    (
        crate::ui_commands::SOURCE,
        r#"pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("ui.find", "Find…", "", "{} open the Find dialog"),
    ("ui.rename", "Rename", "", "{name} rename the object"),
    ("ui.list", "List", "", "{}"),
];
"#,
    ),
    (
        EDITOR,
        r#"const NEEDS_A_PARAM: [&str; 1] = ["doc.setNote"];
pub(crate) const KEY_ONLY_UI: [&str; 1] = ["ui.find"];
pub(crate) const UI_ANSWERS: [&str; 1] = ["ui.list"];
"#,
    ),
    (
        PALETTE,
        r#"const WRAPPED: &[(&str, &str)] = &[("doc.find", "ui.find")];
pub(crate) const PICK_RUNS: &[&str] = &["file.close"];
"#,
    ),
    (
        TREE,
        r#"pub fn tree(size: u32) -> Vec<Node> {
    vec![
        c("Close", "file.close"),
        cp("CMYK Color", "file.colorMode", json!({ "mode": "cmyk" })),
        cp("Any Size", "file.colorMode", json!({ "mode": size })),
        c("Language", "app.language"),
        panel("Layers", "layers"),
    ]
}
"#,
    ),
    (
        STATE,
        r#"pub const ICON_PANELS: &[(&str, &str, &str)] = &[
    #[cfg(not(target_arch = "wasm32"))]
    ("color", "Color", "palette"),
];
impl DockTab {
    pub fn info(self) -> (&'static str, &'static str, &'static str) {
        match self {
            DockTab::Layers => ("layers", "Layers", "layers"),
        }
    }
}
"#,
    ),
    (
        ALIGN,
        r#"pub const COMMANDS: [(&str, Button); 1] = [("align.left", Button::Align("horizontal", "left"))];
pub const ALIGN_TO_COMMANDS: [(&str, AlignTo); 1] = [("align.toSelection", AlignTo::Selection)];
pub const ALIGN: [(&str, &str, &str, &str); 1] = [("dc-al-left", "Left", "horizontal", "left")];
pub const ALIGN_OUTSIDE: [(&str, &str, &str, &str); 0] = [];
pub const DISTRIBUTE: [(&str, &str, &str, &str); 0] = [];
pub const PUSH: [(&str, &str); 0] = [];
const BAR_ALIGN: [&str; 1] = ["align-start-vertical"];
"#,
    ),
    (
        PATHFINDER,
        r#"pub const SHAPE_MODES: [(&str, &str, &str); 1] = [("dc-pf-unite", "Unite", "unite")];
pub const PATHFINDERS: [(&str, &str, &str); 1] = [("dc-pf-divide", "Divide", "divide")];
"#,
    ),
    (
        OPTION_ROWS,
        r#"const EDGES: &str = "ui.align.edges";
const ROWS: [OptionRow; 1] = [OptionRow { id: EDGES, shown: |p| p.edges }];
"#,
    ),
    (
        VARIABLES,
        "fn opened(id: &str) -> Option<&'static str> {\n    Some(match id {\n        \"dataset.new\" => \"New Data Set\",\n        _ => return None,\n    })\n}\n",
    ),
    (
        ICON_DATA,
        "pub static ICONS: &[(&str, &[u8])] = &[];\npub static LUCIDE_ICONS: &[(&str, &[u8])] = &[(\"palette\", include_bytes!(\"palette.svg\"))];\n",
    ),
    (APP_ICONS, "const CLASSIC: &[(&str, &[u8])] = &[];\n"),
    (
        CURSORS,
        "pub static CURSOR_ICONS: AppIcons = AppIcons::new(\n    \"cursors\",\n    None,\n    &[(\"cursor-hand\", include_bytes!(\"cursor-hand.svg\"))],\n);\n",
    ),
    (
        EFFECTS,
        r#"fn effect_catalog() -> Vec<EffectInfo> {
    let mut v = vec![g(BLUR, "Blur", BLUR_MENU, "{}", json!({})), r("svg.filter", "SVG Filter", FILTERS, "{}", json!({}))];
    for (suffix, label) in WARP_STYLES {
        let id = match suffix {
            "arc" => "warp.arc",
            _ => "warp.other",
        };
        v.push(g(id, label, WARP, "{}", json!({})));
    }
    v
}
const BLUR: &str = "blur";
const WARP_STYLES: [(&str, &str); 1] = [("arc", "Arc…")];
"#,
    ),
    (EFFECT_GROUP, "const PATHFINDER_EFFECTS: [(&str, &str, PathfinderOp); 1] = [(\"pathfinder.add\", \"Add\", PathfinderOp::Unite)];\n"),
    (EFFECT_COLOR, "fn catalog() -> Vec<EffectInfo> {\n    vec![e(\"addon.color.invert\", \"Invert\", \"{}\", json!({}))]\n}\n"),
    (EFFECT_HALFTONE, "fn catalog() -> Vec<EffectInfo> {\n    vec![EffectInfo { id: \"addon.color.halftone\", label: \"Halftone\" }]\n}\n"),
    (EFFECT_PATH, "fn catalog() -> Vec<EffectInfo> {\n    vec![entry(\"addon.path.close\", \"Close\", \"{}\", json!({}), &[])]\n}\n"),
    (
        BAR,
        r#"fn show(ui: &mut Ui) {
    Button::new(tl!("Edit")).icon(IconId::new("search")).show(ui);
    Button::command("file.close").sizing(Sizing::FillWidth).label(tl!("Close File")).show(ui);
}
fn default_actions(app: &mut App) -> Vec<(QuickAction, bool)> {
    add(true, tl!("Close"), "file.close");
    add(true, tl!("Isolate Group"), "object.isolate");
}
fn choices(ui: &mut Ui) {
    let entries = [Entry::new(1, tl!("Line")).icon(IconSpec::svg(IconId::new("search")))];
    Segmented::new(tl!("Action"), Bind::given(action), &entries).show(ui);
    let entries = [Entry::new(2, tl!("Inches"))];
    Select::new(tl!("Units"), Bind::given(unit), &entries).show(ui);
}
"#,
    ),
    (
        QUICK_ACTIONS,
        r#"fn action_icon(id: &str) -> Option<&'static str> {
    Some(match id {
        "object.expand" | "object.isolate" => "search",
        _ => return None,
    })
}
"#,
    ),
];

const TEXT_BUTTONS: &str = "# Buttons that show text.\nreason: one choice from a list\nfile.colorMode {\"mode\":*}\n";

const BY_DESIGN: &[Words] = &[Words { why: WIDE, file: "panels/properties.rs", labels: &[r#"tl!("Close File")"#] }];

/// Two types with a limit of the same name.
const LIMITS: &str = "impl SavedView {\n    pub const MAX: usize = 0;\n}\nimpl SavedSelection {\n    pub const MAX: usize = 1;\n}\n";

/// The files of [`APP`] after each of `edits`, a file with the text to replace and the new one, and an empty
/// file for each of the other bars.
fn edited(edits: &[(&str, &str, &str)]) -> Vec<(String, String)> {
    let mut sources: Vec<(String, String)> = APP.iter().map(|(path, src)| ((*path).to_owned(), (*src).to_owned())).collect();
    let others = BARS.iter().map(|bar| format!("{UI}{bar}.rs")).filter(|path| path != BAR);
    sources.extend(others.map(|path| (path, String::new())));
    for (path, from, to) in edits {
        let (_, src) = sources.iter_mut().find(|(found, _)| found == path).unwrap();
        assert!(src.contains(from), "{path} has no {from}");
        *src = src.replace(from, to);
    }
    sources
}

/// What the check says of [`edited`].
fn checked(edits: &[(&str, &str, &str)], text: &str, close: &str) -> Checked {
    check_sources(&edited(edits), text, close).unwrap()
}

fn check_sources(sources: &[(String, String)], text: &str, close: &str) -> Result<Checked, String> {
    let limits = [(format!("{DOC}records.rs"), LIMITS.to_owned())];
    let input = Input {
        sources,
        limits: &limits,
        drawings: HashMap::from([
            ("assets/icons/dc-blur.svg", "<svg>blur</svg>"),
            ("assets/icons/dc-close.svg", close),
            ("assets/icons/dc-recent.svg", "<svg>recent</svg>"),
        ]),
        framework: [
            "layers",
            "search",
            "dc-pf-unite",
            "dc-pf-divide",
            "dc-al-left",
            "align-start-vertical",
            "fx-add",
            "fx-arc",
            "fx-invert",
            "fx-halftone",
            "fx-close",
        ]
        .map(str::to_owned)
        .into(),
        text,
        words: BY_DESIGN,
    };
    check(&input)
}

/// The error that stops the check of `sources`.
fn error(sources: &[(String, String)]) -> String {
    check_sources(sources, TEXT_BUTTONS, "<svg>close</svg>").unwrap_err()
}

/// The first sentence of each problem that one edit makes.
fn hits(path: &str, from: &str, to: &str) -> Vec<String> {
    first_sentences(checked(&[(path, from, to)], TEXT_BUTTONS, "<svg>close</svg>"))
}

fn first_sentences(checked: Checked) -> Vec<String> {
    checked.hits.iter().map(|hit| hit.split(". ").next().unwrap_or_default().to_owned()).collect()
}

#[test]
fn buttons_that_have_their_icons_pass() {
    let checked = checked(&[], TEXT_BUTTONS, "<svg>close</svg>");
    assert_eq!(checked.hits, Vec::<String>::new());
    // Close, the recent file, Find and the two rows of the color mode. The alias, the query, the commands that
    // need a value and the language are no buttons.
    assert_eq!(checked.commands, 5);
}

#[test]
fn a_command_without_an_icon_is_found_where_it_is_declared() {
    let without = "has no icon, so a custom toolbar shows its label";
    assert_eq!(hits(ENGINE, "\"{text}\"", "\"{text?}\""), [format!("{ENGINE}:7: `doc.addNote` {without}")]);
    let ui = crate::ui_commands::SOURCE;
    assert_eq!(hits(ui, "\"{name} rename", "\"{name?} rename"), [format!("{ui}:3: `ui.rename` {without}")]);
    let row = "c(\"Close\", \"file.close\"),";
    let with_params = format!("{row}\n        cp(\"Fit\", \"view.fit\", json!({{ \"to\": \"art\", \"all\": true }})),");
    assert_eq!(hits(TREE, row, &with_params), [format!("{TREE}:4: `view.fit {{\"all\":true,\"to\":\"art\"}}` {without}")]);
}

#[test]
fn a_command_that_a_macro_declares_needs_an_icon_only_in_code_that_ships() {
    let of_engine = "fn specs() -> Vec<CommandSpec> {\n    vec![";
    let checks = r#"const fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, params, run }
}
macro_rules! note {
    ($id:literal) => {
        vec![spec($id, "Note", "{}", run)]
    };
}
#[cfg(test)]
mod checks {
    fn specs() -> Vec<CommandSpec> {
        note!("doc.note")
    }
}
"#;
    let in_tests = format!("{checks}{of_engine}");
    assert_eq!(hits(ENGINE, of_engine, &in_tests), Vec::<String>::new());
    let shipped = [format!("{ENGINE}:12: `doc.note` has no icon, so a custom toolbar shows its label")];
    assert_eq!(hits(ENGINE, of_engine, &in_tests.replace("#[cfg(test)]\n", "")), shipped);
}

#[test]
fn an_icon_that_nothing_draws_is_found() {
    let expected = format!("{ICONS_RS}:3: no icon is called `serch`: neither the app nor the framework draws it");
    assert_eq!(hits(ICONS_RS, "\"search\"", "\"serch\""), [expected]);
    let expected = format!("{BAR}:2: no icon is called `serch`: neither the app nor the framework draws it");
    assert_eq!(hits(BAR, "(\"Edit\")).icon(IconId::new(\"search\"))", "(\"Edit\")).icon(IconId::new(\"serch\"))"), [expected]);
    let expected = format!("{QUICK_ACTIONS}:3: no icon is called `serch`: neither the app nor the framework draws it");
    assert_eq!(hits(QUICK_ACTIONS, "\"search\"", "\"serch\""), [expected]);
}

#[test]
fn a_registered_cursor_is_an_icon() {
    let (from, named) = ("(\"Edit\")).icon(IconId::new(\"search\"))", "(\"Edit\")).icon(IconId::new(\"cursor-hand\"))");
    assert_eq!(hits(BAR, from, named), Vec::<String>::new());
    let missing = [format!("{BAR}:2: no icon is called `cursor-fist`: neither the app nor the framework draws it")];
    assert_eq!(hits(BAR, from, &named.replace("hand", "fist")), missing);
}

#[test]
fn an_app_icon_name_is_checked_in_a_tuple_and_in_a_call() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let tuple = r#"let (icon, label) = ("dc-missing", "dc-ignored.svg");
    // "dc-comment"
    #[cfg(test)]
    fn test_icon() { let _ = "dc-test"; }
    Button::new(label).icon(IconId::new(icon)).show(ui);"#;
    let call = "Button::new(tl!(\"Edit\")).icon(IconId::new(\n        \"dc-missing\",\n    )).show(ui);";
    let missing = "no icon is called `dc-missing`: neither the app nor the framework draws it";
    assert_eq!(hits(BAR, from, tuple), [format!("{BAR}:2: {missing}")]);
    assert_eq!(hits(BAR, from, call), [format!("{BAR}:3: {missing}")]);
}

#[test]
fn the_dialogs_crate_is_read() {
    assert!(is_source(DIALOG_PANEL));
    let named = hits(ICONS_RS, "(\"file.close\"", "(crate::panels::properties::graph::CLOSE");
    assert_eq!(named, Vec::<String>::new(), "the constant names the command");
    let expected = format!("{DIALOG_PANEL}:3: no icon is called `missing`: neither the app nor the framework draws it");
    assert_eq!(hits(DIALOG_PANEL, "\"layers\"", "\"missing\""), [expected]);
    let words = hits(DIALOG_PANEL, "IconButton::new(IconId::new(\"layers\"))", "Button::new(tl!(\"Tilt\"))");
    assert_eq!(words, [format!("{DIALOG_PANEL}:3: the button `tl!(\"Tilt\")` has no icon")]);
}

#[test]
fn a_panel_button_icon_that_nothing_draws_is_found() {
    for (path, line, icon) in
        [(PATHFINDER, 1, "dc-pf-unite"), (PATHFINDER, 2, "dc-pf-divide"), (ALIGN, 3, "dc-al-left"), (ALIGN, 7, "align-start-vertical")]
    {
        let expected = format!("{path}:{line}: no icon is called `missing`: neither the app nor the framework draws it");
        assert_eq!(hits(path, &format!("\"{icon}\""), "\"missing\""), [expected]);
    }
}

#[test]
fn a_quick_action_without_an_icon_is_found() {
    let expected = format!("{BAR}:7: the Quick Action `object.isolate` has no icon");
    assert_eq!(hits(QUICK_ACTIONS, " | \"object.isolate\"", ""), [expected]);
}

#[test]
fn a_second_icon_for_the_same_command_is_found() {
    let row = r#"("file.close", "dc-close"),"#;
    let duplicate = format!("{row}\n    (\n        \"file.close\", \"layers\",\n    ),");
    assert_eq!(hits(ICONS_RS, row, &duplicate), [format!("{ICONS_RS}:3: `file.close` already has an icon at {ICONS_RS}:2")]);
}

#[test]
fn a_drawing_without_a_command_row_is_found() {
    let expected = format!("{ICONS_RS}:14: no row of `ICONS` or `SLOT_ICONS` uses `dc-close`");
    let from = r#"("file.close", "dc-close")"#;
    let to = r#"("file.close", "layers")"#;
    assert_eq!(hits(ICONS_RS, from, to), std::slice::from_ref(&expected));
    let button = "fn logo(ui: &mut Ui) {\n    IconButton::new(IconId::new(\"dc-close\")).show(ui);\n}\nconst CLASSIC";
    let edits = [(ICONS_RS, from, to), (APP_ICONS, "const CLASSIC", button)];
    assert_eq!(first_sentences(checked(&edits, TEXT_BUTTONS, "<svg>close</svg>")), [expected]);
}

#[test]
fn an_icon_or_a_drawing_that_two_buttons_share_is_found() {
    let shared = hits(ICONS_RS, "\"search\"", "\"dc-close\"");
    assert_eq!(shared, [format!("{ICONS_RS}:3: `dc-close` is already the icon of the button at {ICONS_RS}:2")]);
    let alike = first_sentences(checked(&[], TEXT_BUTTONS, "<svg>blur</svg>\n"));
    assert_eq!(alike, [format!("{ICONS_RS}:14: `dc-close` is the same drawing as `dc-blur`")]);
}

#[test]
fn a_panel_or_an_effect_without_an_icon_is_found() {
    let panel = hits(TREE, "panel(\"Layers\", \"layers\")", "panel(\"Links\", \"links\")");
    assert_eq!(panel, [format!("{TREE}:7: the panel `links` has no icon")]);
    assert_eq!(hits(EFFECTS, "const BLUR: &str = \"blur\"", "const BLUR: &str = \"glow\""), [format!("{EFFECTS}:2: the effect `glow` has no icon")]);
}

#[test]
fn an_effect_from_a_loop_or_add_on_without_an_icon_is_found() {
    for (path, line, id) in [
        (EFFECT_GROUP, 1, "pathfinder.add"),
        (EFFECTS, 5, "warp.arc"),
        (EFFECT_COLOR, 2, "addon.color.invert"),
        (EFFECT_HALFTONE, 2, "addon.color.halftone"),
        (EFFECT_PATH, 2, "addon.path.close"),
    ] {
        assert_eq!(hits(path, &format!("\"{id}\""), "\"missing\""), [format!("{path}:{line}: the effect `missing` has no icon")]);
    }
    assert_eq!(hits(EFFECTS, "(\"arc\", \"Arc…\")", "(\"other\", \"Other…\")"), [format!("{EFFECTS}:6: the effect `warp.other` has no icon")]);
}

#[test]
fn a_text_button_needs_its_entry_and_an_entry_its_button() {
    let of = |text: &str| first_sentences(checked(&[], text, "<svg>close</svg>"));
    let row = |line: u32, mode: &str| format!("{TREE}:{line}: `file.colorMode {{\"mode\":{mode}}}` has no icon, so a custom toolbar shows its label");
    assert_eq!(of("# No entry.\n"), [row(4, "\"cmyk\""), row(5, "*")]);
    let stale = format!("{TEXT_BUTTONS}\nview.rotate {{\"angle\":*}}\n");
    assert_eq!(of(&stale), [format!("{TEXT}:5: no button without an icon is `view.rotate {{\"angle\":*}}`")]);
    let drawn = of(&format!("{TEXT_BUTTONS}ui.find\n"));
    assert_eq!(drawn, [format!("{TEXT}:4: no button without an icon is `ui.find`")]);
    let unseen = of(&format!("{TEXT_BUTTONS}doc.addNote {{\"text\":*}}\n"));
    assert_eq!(unseen, Vec::<String>::new(), "a loop can make the menu rows of a command that the source names");
    let no_reason = of("file.colorMode {\"mode\":*}\n");
    assert_eq!(no_reason[0], format!("{TEXT}:1: `file.colorMode {{\"mode\":*}}` has no `reason:` line before it"));
}

#[test]
fn the_rows_of_a_loop_can_have_an_entry_beside_their_commands_icon() {
    let row = (TREE, "c(\"Close\", \"file.close\")", "cp(\"Close\", \"file.close\", json!({ \"at\": size }))");
    let of = |text: &str| first_sentences(checked(&[row], text, "<svg>close</svg>"));
    assert_eq!(of(TEXT_BUTTONS), Vec::<String>::new());
    assert_eq!(of(&format!("{TEXT_BUTTONS}file.close {{\"at\":*}}\n")), Vec::<String>::new());
}

#[test]
fn an_option_button_needs_an_icon_or_an_entry() {
    let no_icon = hits(BAR, ".icon(IconId::new(\"search\"))", "");
    assert_eq!(no_icon, [format!("{BAR}:2: the button `tl!(\"Edit\")` has no icon")]);
    let button = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let later = "let button = if wide { Button::new(tl!(\"Edit\")) } else { Button::new(tl!(\"Edit\")) };\n    let button = button.icon(IconId::new(\"search\"));";
    assert_eq!(hits(BAR, button, later), Vec::<String>::new(), "a later statement gives the icon");
    assert_eq!(hits(BAR, button, &later.replace("button.icon", "other.icon")).len(), 2, "to another button");
    let renamed = hits(BAR, "tl!(\"Close File\")", "tl!(\"Close All\")");
    assert_eq!(renamed.len(), 2, "{renamed:#?}");
    assert_eq!(renamed[0], format!("{BAR}:3: the button `tl!(\"Close All\")` has no icon"));
    assert!(renamed[1].contains("`WORD_BUTTONS` lists `tl!(\"Close File\")`"), "{renamed:#?}");
}

#[test]
fn a_mutable_button_can_get_its_icon_later() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let later = "let mut button = Button::new(tl!(\"Edit\"));\n    button = button.icon(IconId::new(\"search\"));\n    button.show(ui);";
    assert_eq!(hits(BAR, from, later), Vec::<String>::new());
}

#[test]
fn a_button_can_get_its_icon_in_a_match() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let later = r#"let button = Button::new(tl!("Edit"));
    let button = match icon { Some(icon) => button.icon(IconId::new(icon)), None => button };
    button.show(ui);"#;
    assert!(hits(BAR, from, later).is_empty());
}

#[test]
fn a_later_button_does_not_give_the_first_button_an_icon() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let later = r#"let button = Button::new(tl!("Edit"));
    button.show(ui);
    let button = Button::new(tl!("Other"));
    let button = button.icon(IconId::new("search"));
    button.show(ui);"#;
    let expected = format!("{BAR}:2: the button `tl!(\"Edit\")` has no icon");
    assert_eq!(hits(BAR, from, later), std::slice::from_ref(&expected));
    let compared = later.replacen("button.show(ui);", "let _ = button == other;", 1);
    assert_eq!(hits(BAR, from, &compared), [expected]);
}

#[test]
fn a_button_shown_in_a_block_does_not_get_the_icon_of_the_blocks_button() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let block = r#"let button = {
        Button::new(tl!("First")).show(ui);
        Button::new(tl!("Second"))
    };
    let button = button.icon(IconId::new("search"));
    button.show(ui);"#;
    assert_eq!(hits(BAR, from, block), [format!("{BAR}:3: the button `tl!(\"First\")` has no icon")]);
}

#[test]
fn a_button_of_a_tuple_gets_the_icon_of_its_own_name() {
    let from = "Button::new(tl!(\"Edit\")).icon(IconId::new(\"search\")).show(ui);";
    let pair = r#"let (first, mut second) = (
        Button::new(tl!("First")),
        Button::new(tl!("Second")),
    );
    first.icon(IconId::new("search")).show(ui);
    second = second.icon(IconId::new("layers"));
    second.show(ui);"#;
    assert_eq!(hits(BAR, from, pair), Vec::<String>::new());
    let no_icon = |line: usize, label: &str| format!("{BAR}:{line}: the button `tl!(\"{label}\")` has no icon");
    assert_eq!(hits(BAR, from, &pair.replace("first.icon", "other.icon")), [no_icon(3, "First")]);
    assert_eq!(hits(BAR, from, &pair.replace("second.icon", "other.icon")), [no_icon(4, "Second")]);

    let nested = r#"let ((first, _), .., last): (Pair, u8, Button, Button) = (
        (Button::new(tl!("First")), 1),
        2,
        Button::new(tl!("Left Out")),
        Button::new(tl!("Last")),
    );
    first.icon(IconId::new("search")).show(ui);
    last.icon(IconId::new("layers")).show(ui);"#;
    assert_eq!(hits(BAR, from, nested), [no_icon(5, "Left Out")]);
    assert_eq!(hits(BAR, from, &nested.replace("last.icon", "other.icon")), [no_icon(5, "Left Out"), no_icon(6, "Last")]);
}

#[test]
fn a_numbered_family_ends_at_its_last_number() {
    let family = Family { start: "file.openRecent".to_owned(), last: 10, icon: String::new(), at: String::new() };
    let numbers = ["1", "9", "10", "", "0", "01", "11", "x", "+1", "99999999999999999999999"];
    let of_family = numbers.map(|number| family.has(&format!("file.openRecent{number}")));
    assert_eq!(of_family, [true, true, true, false, false, false, false, false, false, false]);

    let without = [format!("{ENGINE}:6: `file.openRecent1` has no icon, so a custom toolbar shows its label")];
    assert_eq!(hits(ICONS_RS, "MAX: usize = 1", "MAX: usize = 0"), without);
    for last in ["0", "0usize", "engine::doc::SavedView::MAX"] {
        assert_eq!(hits(ICONS_RS, "MAX, \"dc", &format!("{last}, \"dc")), without, "{last}");
    }
    for last in ["1", "1_0", "engine::doc::SavedSelection::MAX"] {
        assert_eq!(hits(ICONS_RS, "MAX, \"dc", &format!("{last}, \"dc")), Vec::<String>::new(), "{last}");
    }
    let elsewhere = |value: &str| {
        let constant = format!("const LAST: usize = {value};\npub const CLOSE");
        edited(&[(ICONS_RS, "MAX, \"dc", "crate::panels::LAST, \"dc"), (DIALOG_PANEL, "pub const CLOSE", &constant)])
    };
    let checked = check_sources(&elsewhere("0"), TEXT_BUTTONS, "<svg>close</svg>").unwrap();
    assert_eq!(first_sentences(checked), without);
    let same_name = edited(&[
        (ICONS_RS, "MAX, \"dc", "crate::graph::LAST, \"dc"),
        (DIALOG_PANEL, "pub const CLOSE", "const LAST: usize = 0;\npub const CLOSE"),
        (PALETTE, "const WRAPPED", "const LAST: usize = 5;\nconst WRAPPED"),
    ]);
    let checked = check_sources(&same_name, TEXT_BUTTONS, "<svg>close</svg>").unwrap();
    assert_eq!(first_sentences(checked), without, "the constant of the module that the path names");

    let unread = format!("icons: {ICONS_RS}:11: the last number of `file.openRecent` is not read");
    let first = |error: String| error.split(". ").next().unwrap_or_default().to_owned();
    assert_eq!(first(error(&elsewhere("limit()"))), unread, "a value that is not a number");
    assert_eq!(first(error(&elsewhere("2;\nconst LAST: usize = 3"))), unread, "two constants that differ");
    assert_eq!(first(error(&edited(&[(ICONS_RS, "MAX, \"dc", "NONE, \"dc")]))), unread, "no such constant");
}

#[test]
fn a_moved_file_list_or_function_is_named_with_the_constant_to_correct() {
    let icons_rs = file!().replace("icons/tests.rs", "icons.rs").replace("icons\\tests.rs", "icons.rs");
    let place = |path: &str, declared: &str| {
        format!("If it moved, correct the path `{path}` in {declared}. `is_source` in {icons_rs} has the crates that the step reads")
    };
    let ui = crate::ui_commands::SOURCE;
    for (path, declared) in [(VARIABLES, icons_rs.as_str()), (EFFECT_PATH, &icons_rs), (ui, "xtask/src/ui_commands.rs")] {
        let mut sources = edited(&[]);
        sources.retain(|(found, _)| found != path);
        assert_eq!(error(&sources), format!("icons: {path} was not found. {}", place(path, declared)));
    }
    let list = error(&edited(&[(OPTION_ROWS, "const ROWS", "const MOVED")]));
    assert_eq!(list, format!("icons: {OPTION_ROWS} has no list `ROWS`. {}", place(OPTION_ROWS, &icons_rs)));
    let function = error(&edited(&[(VARIABLES, "fn opened", "fn moved")]));
    assert_eq!(function, format!("icons: {VARIABLES} has no function `opened`. {}", place(VARIABLES, &icons_rs)));
}

#[test]
fn a_bar_without_a_file_is_found() {
    let mut sources = edited(&[]);
    sources.retain(|(path, _)| !path.contains("canvas/task_bar"));
    let checked = check_sources(&sources, TEXT_BUTTONS, "<svg>close</svg>").unwrap();
    let icons_rs = file!().replace("icons/tests.rs", "icons.rs").replace("icons\\tests.rs", "icons.rs");
    assert_eq!(first_sentences(checked), [format!("{icons_rs}: `BARS` lists `canvas/task_bar`, and the interface has no such file")]);
}

#[test]
fn a_segmented_entry_needs_an_icon() {
    let icon = ".icon(IconSpec::svg(IconId::new(\"search\")))";
    assert_eq!(hits(BAR, icon, ""), [format!("{BAR}:10: the button `tl!(\"Line\")` has no icon")]);
}

#[test]
fn the_names_of_the_frameworks_catalog_are_read() {
    let toml = "[catalog]\nversion = 1\n\n[[icon]]\nname = \"search\"\nfile = \"search.svg\"\n\n[[icon]]\nname = \"x\"\n";
    assert_eq!(names_in(toml), BTreeSet::from(["search", "x"].map(str::to_owned)));
}
