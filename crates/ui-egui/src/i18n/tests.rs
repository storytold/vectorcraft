use super::*;

mod placeholders;
mod warnings;

const ZH: fn() -> Lang = || lang("zh-hant");

/// The language with `code`.
pub(crate) fn lang(code: &str) -> Lang {
    Lang::from_code(code).unwrap_or_else(|| panic!("{code} registered"))
}

/// The outer language is back after a nested call and after one that panics.
#[test]
fn in_language_puts_the_outer_language_back() {
    in_language(lang("fr"), || {
        assert_eq!(in_language(lang("de"), current), lang("de"));
        assert_eq!(current(), lang("fr"));
        let unwound = std::panic::catch_unwind(|| in_language(lang("de"), || panic!("the rows failed")));
        assert!(unwound.is_err());
        assert_eq!(current(), lang("fr"));
    });
}

#[test]
fn a_plugins_tool_keeps_its_name_and_is_told_from_a_built_in_one() {
    let shown = |code: &str, id, label| tool_name(lang(code), &tool(id, label));
    assert_eq!(shown("fr", "star", "Star Tool"), "Outil Étoile");
    assert_ne!(tr(lang("fr"), "Save"), "Save", "the app translates this word");
    assert_eq!(shown("fr", "plugin.a", "Save"), "Save");
    assert_eq!(shown("fr", "plugin.a", "outil étoile"), marked("fr", "outil étoile"));
    assert_eq!(shown("es", "plugin.a", "Outil Étoile"), "Outil Étoile");
}

/// `name` with the marker of a plug-in's tool, as the language `code` words it.
fn marked(code: &str, name: &str) -> String {
    fmt(tr(lang(code), "{name} (Plug-in)"), &[("name", name)])
}

fn tool(id: &'static str, label: &'static str) -> vectorcraft_tools::ToolInfo {
    vectorcraft_tools::ToolInfo { id, label, shortcut: None, icon: "star" }
}

#[test]
fn the_status_bar_shortens_only_built_in_tool_names() {
    assert_eq!(status_tool_name(Lang::EN, &tool("star", "Star Tool")), "Star");
    assert_eq!(status_tool_name(Lang::EN, &tool("plugin.a", "Trail Tool")), "Trail Tool");
}

#[test]
fn the_plugin_marker_can_move_before_the_name() {
    let rows = "\t{name} (Plug-in)\tErweiterung: {name}\n\tStar Tool\tSternwerkzeug";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    assert_eq!(tool_name_in(&catalog, de, &tool("plugin.a", "Sternwerkzeug")), "Erweiterung: Sternwerkzeug");
    assert_eq!(tool_name_in(&catalog, de, &tool("plugin.a", "Star (Plug-in)")), "Erweiterung: Star");
}

#[test]
fn palette_and_retained_help_results_show_the_toolbar_tool_name() {
    if !crate::testing::in_own_process("i18n::tests::palette_and_retained_help_results_show_the_toolbar_tool_name") {
        return;
    }
    use serde_json::json;
    use vectorcraft_plugins::permissions::{Grant, GrantToken};
    use vectorcraft_plugins::{Limits, Plugin, registry};

    let id = "test.tool-labels";
    let manifest = json!({
        "id": id, "name": "Outil Étoile", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool",
        "toolGroup": "rectangle", "permissions": ["ui.tool"],
    });
    let bytes = wat::parse_str(vectorcraft_plugins::wat::tool(&manifest.to_string(), &[("down", "{}")])).unwrap();
    let plugin = Plugin::load(&bytes, Limits::default()).unwrap();
    registry::grant(GrantToken::after_engine_approval(Grant {
        id: id.into(),
        hash: plugin.hash().into(),
        permissions: plugin.manifest().permissions(),
    }));
    registry::install(plugin).unwrap();

    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let id = vectorcraft_tools::plugin_tool::tool_id(id);
    let hit_label = |results: &serde_json::Value| {
        results["results"].as_array().unwrap().iter().find(|hit| hit["kind"] == "tool" && hit["id"] == id).unwrap()["label"].clone()
    };
    let found = in_language(Lang::EN, || app.run("help.discover.search", json!({"query": id})).unwrap());
    assert_eq!(hit_label(&found), "Outil Étoile");
    in_language(lang("fr"), || {
        let retained = app.run("help.discover", json!({})).unwrap();
        let want = marked("fr", "Outil Étoile");
        assert_eq!(hit_label(&retained), want);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let result = crate::palette::button_text(&mut app, ui, &format!("tool:{id}")).unwrap();
            assert_eq!(result.label, want);
        });
        output.textures_delta.clear();
    });
}

#[test]
fn compensation_warning_translates_alone_and_in_an_open_summary() {
    let warning = vectorcraft_engine::cmd::colormgmt::CMYK_BPC_WARNING;
    let translated = "CMYK compensation warning in the test locale.";
    let catalog_text = format!("@msg\t{warning}\t{translated}\n@msg\tOpened with 1 note: {{first}}\tOpened: {{first}}");
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), catalog_text)], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    assert_eq!(message_in(&catalog, de, warning), translated);
    assert_eq!(message_in(&catalog, de, &format!("Opened with 1 note: {warning}")), format!("Opened: {translated}"));
    assert_eq!(message_in(&catalog, Lang::EN, warning), warning);
}

/// The message for a layer entering isolation mode shows in the interface language with the layer's name as it is,
/// and a message a script raises with the same words shows as it was given.
#[test]
fn only_the_apps_own_queued_messages_are_translated() {
    use vectorcraft_engine::cmd::toast::{Level, Toast};
    let rows = "\tOpacity\tDeckkraft\n@msg\tLayer [{name}] entered isolation mode.\tEbene [{name}] ist isoliert.";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();

    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &serde_json::json!({"width": 100, "height": 100})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("layer.setProps", &serde_json::json!({"id": layer, "name": "Opacity"})).unwrap();
    s.execute("object.isolate", &serde_json::json!({"id": layer})).unwrap();
    let [own] = &s.take_toasts()[..] else { panic!("one message") };
    let given = Toast::new(own.message.clone(), Level::Info);
    assert_eq!(toast_text_in(&catalog, de, own.clone()), "Ebene [Opacity] ist isoliert.");
    assert_eq!(toast_text_in(&catalog, Lang::EN, own.clone()), own.message);
    assert_eq!(toast_text_in(&catalog, de, given), own.message);
    assert!(message_literals().contains("Layer [{name}] entered isolation mode."), "the list for translators has it");
}

/// A paste's message shows the feature it dropped by the label's exact message row, else its plain
/// row, or by the unknown feature's message row, and keeps an unknown feature's own name. The same
/// word in another message's `{first}` is not a label.
#[test]
fn a_paste_message_translates_the_feature_it_dropped() {
    let pasted = crate::sysclip::PASTED_WITH_LOSSES.join("|");
    let rows = format!(
        "\tOpacity\tDeckkraft\n\tType\tText\n@msg\tType\tSchrift\n@msgplural\t{pasted}\tOhne {{n}} Merkmal: {{first}}|Ohne {{n}} Merkmale: {{first}}\n\
         @msg\t{}\tUnbekannt: {{name}}\n@msg\tOpened with 1 note: {{first}}\tOffen: {{first}}",
        crate::sysclip::UNKNOWN_FEATURE
    );
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows)], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(catalog.check_all().is_empty());
    let de = catalog.from_code("de").expect("German offered in the fixture");
    let shown = |n: usize, label: &str| message_in(&catalog, de, &crate::sysclip::pasted_with_losses(n, label));
    assert_eq!(shown(1, "Opacity"), "Ohne 1 Merkmal: Deckkraft");
    assert_eq!(shown(2, "Opacity"), "Ohne 2 Merkmale: Deckkraft");
    assert_eq!(shown(1, "Type"), "Ohne 1 Merkmal: Schrift", "a message row comes before the plain row");
    assert_eq!(shown(1, "Unknown feature: Type"), "Ohne 1 Merkmal: Unbekannt: Type");
    assert_eq!(shown(1, "Tables"), "Ohne 1 Merkmal: Tables", "a label with no row stays in English");
    assert_eq!(message_in(&catalog, de, "Opened with 1 note: Opacity"), "Offen: Opacity");
}

/// A status message with only a plain row shows by it, with the names of the glyph and the fonts as they are. Its own
/// `@msg` row comes first, and a label that is no status message gets no message row.
#[test]
fn a_status_message_shows_by_its_plain_row() {
    let glyph = "{glyph} is a glyph of {font}, not of the font the selected text is set in ({text_font}).";
    let rows = format!(
        "\tNo unused symbols\tAlle Symbole verwendet\n\tCopied finding\tKopiert\n\tLayers\tEbenen\n\t{glyph}\t{{glyph}}: {{font}}, nicht {{text_font}}\n\
         @msg\tCopied finding\tErgebnis kopiert\n@msg\tType\tSchrift"
    );
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), with_status_rows(rows))], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(catalog.check_all(), [""; 0]);
    let de = catalog.from_code("de").expect("German offered in the fixture");
    let shown = |status: &str| message_in(&catalog, de, status);
    assert_eq!(shown("No unused symbols"), "Alle Symbole verwendet");
    assert_eq!(shown("Copied finding"), "Ergebnis kopiert");
    assert_eq!(shown("Layers"), "Layers");
    let status = fmt(glyph, &[("glyph", "Type"), ("font", "Type"), ("text_font", "Type")]);
    assert_eq!(shown(&status), "Type: Type, nicht Type");
}

/// Each text of [`STATUS_ROWS`] is one the interface shows, some catalog translates it, and it has a message row in each
/// catalog that has its plain row.
#[test]
fn the_plain_rows_of_status_messages_are_message_rows() {
    let (literals, messages, catalog) = (tl_literals(), message_literals(), shared());
    for text in STATUS_ROWS {
        assert!(literals.contains(*text) || messages.contains(*text), "no status shows {text:?}");
        let translated = |lang: &Lang| catalog.get(*lang, "@msg", text).is_some();
        assert!(Lang::all().any(|lang| translated(&lang)), "no catalog has a row for {text:?}");
        let untranslated: Vec<_> = Lang::all().filter(|lang| has(*lang, text) && !translated(lang)).map(LangExt::code).collect();
        assert_eq!(untranslated, [""; 0], "{text:?}");
    }
}

/// The report lists a label translated only where it is drawn, and the paste message around it.
#[test]
fn untranslated_report_checks_the_features_a_paste_drops() {
    assert!(tl_literals().contains("Merged cells"));
    let reported = reported_messages();
    assert!(reported.contains("Pasted without {n} feature: {first}|Pasted without {n} features: {first}"));
    assert!(reported.contains("Unknown feature: {name}"));
}

/// Each warning about what reading a file removed, reset or merged shows by the row of its own
/// template, and the report lists that template.
#[test]
fn the_warnings_of_a_file_being_read_translate_by_their_templates() {
    use vectorcraft_doc::{BeyondCanvas, depth, lost::Lost};
    let templates = vectorcraft_doc::read_notes::templates();
    let reported = reported_messages();
    let unlisted: Vec<_> = templates.iter().filter(|t| !reported.contains(*t)).collect();
    assert!(unlisted.is_empty(), "the report skips {unlisted:?}");
    // Each row marks the English text, so a message shown with another template's row differs.
    let rows: Vec<String> = templates
        .iter()
        .enumerate()
        .map(|(i, template)| match template.split_once('|') {
            Some((one, other)) => format!("@msgplural\t{template}\t[{i}] {one}|[{i}] {other}"),
            None => format!("@msg\t{template}\t[{i}] {template}"),
        })
        .collect();
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.join("\n"))], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(catalog.check_all(), Vec::<String>::new());
    let de = catalog.from_code("de").expect("German offered in the fixture");
    for n in [1, 2] {
        let mut notes = BeyondCanvas { objects: n, artboards: n, guides: n, ruler_origin: true, canvas_center: true, ..Default::default() }.notes();
        notes.extend(Lost { mockups: n, distortions: n, blends: n }.notes());
        notes.extend([depth::merged_note(), depth::symbols_note()]);
        assert_eq!(notes.len(), templates.len(), "{notes:?}");
        for (i, note) in notes.iter().enumerate() {
            assert_eq!(message_in(&catalog, de, note), format!("[{i}] {note}"));
        }
    }
}

#[test]
fn counted_import_warnings_translate_the_forms_the_importers_report() {
    let cases = [
        (b"IN;SP1;PD1016,0;PU;ZZ;".as_slice(), "1 instruction", "1 instruction", "ignorée"),
        (b"IN;SP1;PD1016,0;PU;ZZ;QQ;".as_slice(), "2 instructions", "2 instructions", "ignorées"),
    ];
    for (bytes, english_count, french_count, french_verb) in cases {
        let result = vectorcraft_cad::hpgl::import(bytes).expect("valid HP-GL plot");
        let warning = result.warnings.iter().find(|w| w.starts_with(english_count)).expect("import warning");
        let shown = message(lang("fr"), warning);
        assert!(shown.starts_with(french_count) && shown.ends_with(french_verb), "{shown}");
    }
    for (warning, expected) in [
        ("1 record of kinds VectorCraft doesn't read was skipped", "se omitió 1 registro"),
        ("2 records of kinds VectorCraft doesn't read were skipped", "se omitieron 2 registros"),
    ] {
        let shown = message(lang("es"), warning);
        assert!(shown.starts_with(expected), "{shown}");
    }
}

#[test]
fn the_cmyk_warning_translates_converted_and_kept_image_counts() {
    let warning = concat!(
        "this CMYK document has 2 RGB colours and 1 RGB image: they are converted to CMYK through the colour settings, ",
        "so dark ones can come out as rich blacks on several plates; paint them with CMYK colours ",
        "(Edit › Edit Colors › Convert to CMYK) for pure black ink; and 3 RGB images that are written in RGB, ",
        "not CMYK: to write them in CMYK, choose Output › Color conversion › Convert to destination with a CMYK destination, ",
        "or the PDF/X-1a:2001 preset"
    );
    let shown = message(lang("fr"), warning);
    assert!(shown.starts_with("ce document CMJN contient 2 couleurs RVB et 1 image RVB :"), "{shown}");
    assert!(shown.contains("il contient aussi 3 images RVB enregistrées en RVB"), "{shown}");
    assert!(shown.ends_with("ou le paramètre prédéfini PDF/X-1a:2001"), "{shown}");
    let shown = message(lang("ru"), warning);
    assert!(shown.starts_with("в этом документе CMYK есть 2 цвета RGB и 1 изображение RGB: они преобразуются в CMYK"), "{shown}");
    assert!(shown.contains("; кроме того, в нём есть 3 изображения RGB, которые записываются в RGB, а не в CMYK"), "{shown}");
    assert!(shown.ends_with("или набор PDF/X-1a:2001"), "{shown}");
}

/// The Russian rows for messages that the importers and the script host fill with words of their own
/// leave none of those words in English.
#[test]
fn russian_messages_translate_the_words_the_code_fills_in() {
    for (english, russian) in [
        ("`miterLimit` must be from 1 to 500, not 0.5", "`miterLimit` должно быть от 1 до 500, а не 0.5"),
        ("transform: must be a list of 6 numbers", "transform: нужен список из чисел, всего 6"),
        ("notify: give onClick, onChange or onChanging", "notify: укажите onClick, onChange или onChanging"),
        (
            "font styles that aren't available were written in the closest style: Arial Bold was drawn in Inter Regular, \
             Lora Bold was drawn in Lora Regular (pick a style the family has)",
            "недоступные начертания шрифтов записаны в ближайшем начертании: Arial Bold заменено на Inter Regular, \
             Lora Bold заменено на Lora Regular (выберите начертание, которое есть в семействе)",
        ),
        (
            "2 pictures in the Word document were left out: missing from the document or damaged",
            "пропущено 2 рисунка документа Word; причина: файл отсутствует в документе или повреждён",
        ),
        (
            "the Word document's endnotes were placed after its text, numbered from i",
            "концевые сноски из документа Word помещены после его текста, нумерация с i",
        ),
        ("internal error: its thread stopped (please report this bug)", "внутренняя ошибка: поток остановился (пожалуйста, сообщите об этой ошибке)"),
        ("the RTF file's fields without a result were left out", "поля файла RTF без результата пропущены"),
        (
            "linked image 'a.svg' is too large to read: a placeholder keeps its place until it is relinked",
            "связанное изображение 'a.svg' слишком велико для чтения: его место занимает заполнитель, пока связь не восстановлена",
        ),
    ] {
        assert_eq!(message(lang("ru"), english), russian);
    }
}

/// A message with a part that only some cases have, such as the artboard of a plot, shows in Russian in each case, and so
/// does every entry of a list in a message.
#[test]
fn russian_messages_translate_with_and_without_their_optional_parts() {
    let no_match = "Retype: no selected shape matches a glyph of an available font (3 checked)";
    let no_match_ru = "Перенабор: ни одна выделенная фигура не совпадает с глифом доступного шрифта (проверено: 3)";
    let (limit, limit_ru) = (
        "; processing limit reached, some shapes or image parts were omitted",
        "; достигнут предел обработки, некоторые фигуры или части изображений пропущены",
    );
    let (skipped, skipped_ru) = ("; installed fonts not fully compared: 2", "; установленные шрифты, сравненные не полностью: 2");
    for (english, russian) in [
        ("unknown plate `Gold`", "неизвестная пластина `Gold`"),
        ("unknown plate `Gold` (a placed file could not be read)", "неизвестная пластина `Gold` (не удалось прочитать размещённый файл)"),
        (
            "unknown plate `Gold` (a placed file has not been read, and `readFiles` is false)",
            "неизвестная пластина `Gold` (размещённый файл не прочитан, а `readFiles` имеет значение false)",
        ),
        ("the plot is empty", "чертёж для плоттера пуст"),
        ("the plot of artboard 2 is empty", "чертёж монтажной области 2 для плоттера пуст"),
        (
            "the plot is empty: it leaves out hidden or non-printing art",
            "чертёж для плоттера пуст: в него не включено: скрытая или непечатаемая графика",
        ),
        (
            "the plot of artboard 2 is empty: it leaves out art off the artboard and hidden or non-printing art",
            "чертёж монтажной области 2 для плоттера пуст: в него не включено: графика за пределами монтажной области и скрытая или непечатаемая графика",
        ),
        (
            "the plot leaves out art off the artboard, hidden or non-printing art and art with no visible fill or stroke",
            "в чертёж для плоттера не включено: графика за пределами монтажной области, скрытая или непечатаемая графика и графика без видимой заливки и обводки",
        ),
        ("the Word document's footnotes were placed after its text", "сноски из документа Word помещены после его текста"),
        (
            "the Word document's endnotes were placed after its text, numbered from i",
            "концевые сноски из документа Word помещены после его текста, нумерация с i",
        ),
        (
            "the RTF file's own numbering of its footnotes was left out: they are numbered from 1",
            "собственная нумерация в файле RTF пропущена (сноски): нумерация начинается с 1",
        ),
        ("the Word document's footnotes were left out", "сноски документа Word пропущены"),
        (
            "the Word document's footnotes were left out: its package has no `word/footnotes.xml`",
            "из документа Word пропущено: сноски; в его пакете нет `word/footnotes.xml`",
        ),
        (
            "the Word document's endnotes were left out: `word/document.xml` doesn't hold endnotes",
            "из документа Word пропущено: концевые сноски (`word/document.xml` не содержит ожидаемых данных: концевые сноски)",
        ),
        (
            "the Word document's theme fonts were left out: its package has no `word/theme/theme1.xml`",
            "из документа Word пропущено: шрифты темы; в его пакете нет `word/theme/theme1.xml`",
        ),
        (
            "the Word document's styles were left out: its package has no `word/styles.xml`",
            "из документа Word пропущено: стили; в его пакете нет `word/styles.xml`",
        ),
        (
            "the Word document's list numbers, bullets and list indents were left out: `word/numbering.xml` in the Word document is not UTF-8 or UTF-16 text",
            "из документа Word пропущено: номера, маркеры и отступы списков (`word/numbering.xml` в документе Word не является текстом UTF-8 или UTF-16)",
        ),
        ("the Word document's comments and text boxes were left out", "из документа Word пропущено: комментарии и надписи"),
        (
            "fonts that aren't available: art off the artboard (install them, or replace them with Find Font)",
            "недоступные шрифты: art off the artboard (установите их или замените через «Найти шрифт»)",
        ),
        (
            "the Word document's footnotes, headers and footers and text boxes in headers and footers were left out",
            "из документа Word пропущено: сноски, верхние и нижние колонтитулы и надписи в верхних и нижних колонтитулах",
        ),
        (
            "fonts that aren't available: Arial, Helvetica (install them, or replace them with Find Font)",
            "недоступные шрифты: Arial, Helvetica (установите их или замените через «Найти шрифт»)",
        ),
        (no_match, no_match_ru),
        (format!("{no_match}{limit}").as_str(), format!("{no_match_ru}{limit_ru}").as_str()),
        (format!("{no_match}{skipped}").as_str(), format!("{no_match_ru}{skipped_ru}").as_str()),
        (format!("{no_match}{limit}{skipped}").as_str(), format!("{no_match_ru}{limit_ru}{skipped_ru}").as_str()),
    ] {
        assert_eq!(message(lang("ru"), english), russian);
    }
}

/// The warning for an external reference that is left out shows in Russian for each reason, and the reference and its
/// path stay as the drawing names them, also when the path reads like a message.
#[test]
fn the_reasons_for_a_left_out_external_reference_translate() {
    let changed = vectorcraft_doc::source::SourceError::Changed.to_string();
    for (path, why, russian) in [
        ("plan.dxf", " wasn't found", "внешняя ссылка `Plan` (plan.dxf) не найдена: она пропущена"),
        ("plan (2).dxf", " wasn't found", "внешняя ссылка `Plan` (plan (2).dxf) не найдена: она пропущена"),
        ("nothing is selected", " wasn't found", "внешняя ссылка `Plan` (nothing is selected) не найдена: она пропущена"),
        ("plan.dxf", " is past the 256 MB allowance", "внешняя ссылка `Plan` (plan.dxf) превышает допустимый объём 256 МБ: она пропущена"),
        ("plan.dwg", " needs more memory than is free", "внешней ссылке `Plan` (plan.dwg) нужно больше памяти, чем свободно: она пропущена"),
        (
            "plan.dwg",
            " isn't a drawing that can be read",
            "внешняя ссылка `Plan` (plan.dwg) не является чертежом, который можно прочитать: она пропущена",
        ),
        (
            "plan.dwg",
            ": the drawing can't be read: os error 5",
            "внешняя ссылка `Plan` (plan.dwg): невозможно прочитать чертёж: os error 5: она пропущена",
        ),
        (
            "plan.dwg",
            format!(": {changed}").as_str(),
            "внешняя ссылка `Plan` (plan.dwg): файл был изменён или удалён во время чтения: откройте его снова: она пропущена",
        ),
    ] {
        assert_eq!(message(lang("ru"), &format!("the external reference `Plan` ({path}){why}: it is left out")), russian);
    }
}

/// Each style in a long list of replaced font styles shows in Russian, and a font's name keeps its comma.
#[test]
fn every_replaced_font_style_of_a_long_list_translates() {
    let list = |verb: &str| {
        let styles = (1..=8).map(|n| format!("Face {n} Bold {verb} Inter Regular"));
        styles.chain([format!("Stone, Cut Bold {verb} Inter Bold")]).collect::<Vec<_>>().join(", ")
    };
    for (drawn, verb, drawn_ru, verb_ru) in
        [("are drawn", "is drawn in", "нарисованы", "заменяется на"), ("were written", "was drawn in", "записаны", "заменено на")]
    {
        let english = format!("font styles that aren't available {drawn} in the closest style: {} (pick a style the family has)", list(verb));
        let russian = format!(
            "недоступные начертания шрифтов {drawn_ru} в ближайшем начертании: {} (выберите начертание, которое есть в семействе)",
            list(verb_ru)
        );
        assert_eq!(message(lang("ru"), &english), russian);
    }
}

/// A replaced font style whose name holds the words of the warning stays as it is written, and the others translate.
#[test]
fn a_font_style_named_like_the_warning_keeps_its_name() {
    let english = "font styles that aren't available are drawn in the closest style: Face Bold is drawn in Inter Regular, \
                   Face Ink is drawn in Paper is drawn in Inter Bold, Face Ink is drawn in is drawn in Inter Bold (pick a style the family has)";
    let russian = "недоступные начертания шрифтов нарисованы в ближайшем начертании: Face Bold заменяется на Inter Regular, \
                   Face Ink is drawn in Paper is drawn in Inter Bold, Face Ink is drawn in is drawn in Inter Bold (выберите начертание, которое есть в семействе)";
    assert_eq!(message(lang("ru"), english), russian);
}

/// The warnings that the export of a plot returns show in Russian, for a document with one artboard and with two.
#[test]
fn the_warnings_of_an_exported_plot_translate() {
    use serde_json::json;
    for (artboards, empty) in [(1, "чертёж для плоттера пуст"), (2, "чертёж монтажной области 1 для плоттера пуст")]
    {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": artboards})).unwrap();
        let shown = |s: &mut vectorcraft_engine::Session| -> Vec<String> {
            let result = s.execute("document.export", &json!({"format": "hpgl", "artboard": 0})).unwrap();
            let warnings: Vec<String> = serde_json::from_value(result["warnings"].clone()).unwrap();
            warnings.iter().map(|warning| message(lang("ru"), warning)).collect()
        };
        assert_eq!(shown(&mut s), [empty]);
        let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
        s.execute("object.hide", &json!({"ids": [art]})).unwrap();
        assert_eq!(shown(&mut s), [format!("{empty}: в него не включено: скрытая или непечатаемая графика")]);
    }
}

/// An entry of a list without a row stays in English among the others, and so does a list with an entry that the app does
/// not know.
#[test]
fn a_list_with_an_untranslated_entry_keeps_that_entry() {
    let rows = "@msg\tthe plot leaves out {list}\tNicht geplottet: {list}\n\
                @msg\tart off the artboard\tGrafik außerhalb\n\
                variable-list-two\t{0}, {1}\t{0} und {1}";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    for (english, shown) in [
        (
            "the plot leaves out art off the artboard and hidden or non-printing art",
            "Nicht geplottet: Grafik außerhalb und hidden or non-printing art",
        ),
        ("the plot leaves out art off the artboard and notes", "Nicht geplottet: art off the artboard and notes"),
    ] {
        assert_eq!(message_in(&catalog, de, english), shown);
    }
}

/// The languages that are not English, the source language, and have complete catalogs.
fn translated() -> Vec<Lang> {
    Lang::all().filter(|l| l.complete_menus()).collect()
}

/// The embedded catalogs unpacked, as `I18n::from_owned` takes them; every one must unpack.
fn unpacked() -> Vec<(String, String, String)> {
    CATALOGS
        .iter()
        .map(|&(code, bytes, len, _)| (code.to_string(), String::new(), unpack(bytes, len).unwrap_or_else(|e| panic!("{code}: {e}"))))
        .collect()
}

/// The embedded entry of `code`: (code, compressed text, text length).
fn packed(code: &str) -> (&'static str, &'static [u8], usize) {
    CATALOGS.iter().find(|c| c.0 == code).map(|&(code, bytes, len, _)| (code, bytes, len)).unwrap_or_else(|| panic!("{code} embedded"))
}

/// Each embedded name is the `@id language.name` row of its catalog, so the language list and the
/// Preferences dropdown need no catalog unpacked.
#[test]
fn embedded_names_are_each_catalogs_language_name_row() {
    let (i18n, _) = I18n::from_owned(unpacked(), &CATALOGS.iter().map(|c| c.0).collect::<Vec<_>>());
    for &(code, _, _, name) in CATALOGS {
        let lang = i18n.from_code(code).unwrap_or_else(|| panic!("{code} offered"));
        assert!(!name.is_empty(), "{code}: no name embedded");
        assert_eq!(name, i18n.name(lang), "{code}");
    }
}

/// A catalog is embedded compressed and unpacks to its source file byte for byte.
#[test]
fn embedded_catalogs_are_compressed_and_unpack_to_their_source() {
    for code in ["de", "ja"] {
        let (_, bytes, len) = packed(code);
        let file = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join(format!("src/i18n/{code}.tsv"));
        let source = std::fs::read_to_string(file).unwrap();
        assert_eq!(len, source.len(), "{code}");
        assert!(bytes.len() * 2 < len, "{code}: {} bytes embedded for {len}", bytes.len());
        assert_eq!(unpack(bytes, len).as_deref(), Ok(source.as_str()), "{code}");
    }
}

/// Bytes that do not unpack to exactly the recorded length of UTF-8 text, or a length over the
/// limit, give an error instead of a catalog.
#[test]
fn unpacking_rejects_a_catalog_that_does_not_match_its_record() {
    use std::io::Write as _;
    let (_, bytes, len) = packed("de");
    assert!(unpack(bytes, len - 1).is_err(), "more text than recorded");
    assert!(unpack(bytes, len + 1).is_err(), "less text than recorded");
    assert!(unpack(&bytes[..bytes.len() / 2], len).is_err(), "cut short");
    assert!(unpack(b"not a catalog", 13).is_err(), "not Brotli");
    let over = unpack(bytes, MAX_CATALOG_BYTES + 1).unwrap_err();
    assert!(over.contains("limit"), "{over}");
    let mut not_utf8 = Vec::new();
    {
        let mut encoder = brotli::CompressorWriter::new(&mut not_utf8, 4096, 9, 22);
        encoder.write_all(&[b'a', 0xff, b'b']).unwrap();
    }
    assert!(unpack(&not_utf8, 3).is_err(), "not UTF-8");
}

/// Building the catalog set unpacks nothing: a catalog that does not unpack is found only when its
/// language is first looked up in. It then shows English and is reported; the others load.
#[test]
fn a_catalog_is_unpacked_only_when_its_language_is_looked_up_in() {
    static LIST: std::sync::LazyLock<Vec<CatalogEntry>> = std::sync::LazyLock::new(|| {
        let (de, ja) = (packed("de"), packed("ja"));
        vec![(de.0, de.1, de.2, "Deutsch"), ("fr", b"not a catalog", 13, "Français"), (ja.0, ja.1, ja.2, "日本語")]
    });
    static UNPACKS: AtomicUsize = AtomicUsize::new(0);
    fn counted(packed: &[u8], len: usize) -> Result<String, String> {
        UNPACKS.fetch_add(1, Ordering::SeqCst);
        unpack(packed, len)
    }
    let (i18n, problems) = I18n::from_sources(sources(LIST.as_slice(), counted), &["de", "fr", "ja"]);
    assert!(problems.is_empty(), "nothing unpacked yet: {problems:?}");
    let fr = i18n.from_code("fr").unwrap();
    assert_eq!(i18n.name(fr), "Français");
    assert_eq!(i18n.languages().len(), 4);
    assert_eq!(UNPACKS.load(Ordering::SeqCst), 0, "building, codes and names unpack nothing");
    assert_eq!(i18n.t(fr, "Layers"), "Layers");
    let de = i18n.from_code("de").unwrap();
    assert_ne!(i18n.t(de, "Layers"), "Layers");
    assert_eq!(UNPACKS.load(Ordering::SeqCst), 2, "only the two languages looked up in");
    let found = i18n.check_all();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("fr/app: "), "{found:?}");
}

/// (language, context, English source, the term the language uses for it, from its glossary or
/// chosen for its catalog). One row per rule: a term for a concept, a punctuation mark's typography.
const TERMS: &[(&str, &str, &str, &str)] = &[
    ("gu", "", "Save", "સાચવો"),
    ("hi", "", "Save", "सेव"),
    ("hi", "", "Save As…", "सेव ऐज़…"),
    ("hi", "", "Path", "पाथ"),
    ("hi", "", "Selection", "सिलेक्शन"),
    ("zh-hant", "", "Layers", "圖層"),
    ("el", "", "Knockout Group", "Ομάδα διάτρησης"),
    ("el", "", "Page Knockout Group", "Ομάδα διάτρησης σελίδας"),
    ("el", "", "Clip Group", "Ομάδα αποκοπής"),
    ("pl", "", "Artwork", "Kompozycja"),
    ("pl", "", "Off-Artboard Art", "Kompozycja poza obszarami kompozycji"),
    ("pl", "", "Art Brush", "Pędzel artystyczny"),
    ("pl", "", "Line Art and Text Resolution:", "Rozdzielczość grafiki liniowej i tekstu:"),
    ("uk", "", "Color Library", "Бібліотека кольорів"),
    ("uk", "", "Color Library…", "Бібліотека кольорів…"),
    ("nl", "", "Bleed", "Afloop"),
    ("bg", "", "Bleed", "Наддаване"),
    ("vi", "", "Bleed", "Tràn lề"),
    ("tr", "", "Bleed", "Taşma payı"),
    ("tr", "", "Include Bleed", "Taşma Payını Dahil Et"),
    ("tr", "", "Make the bleed values differ", "Taşma payı değerlerinin farklı olmasını sağlayın"),
    ("ca", "", "Bleed", "Sang"),
    ("nb", "", "Bleed", "Utfall"),
    ("da", "", "Marks and Bleeds", "Mærker og beskæring"),
    ("da", "", "Use document bleed settings", "Brug dokumentets beskæringsindstillinger"),
    ("ko", "", "Include Bleed", "도련 포함"),
    ("ta", "", "Bleed", "வெட்டுக்கு வெளிப் பகுதி"),
    ("ta", "page-box", "Bleed", "வெட்டுக்கு வெளிப் பகுதி"),
    // A field label's colon: French puts a no-break space before it, Chinese and Japanese write a
    // full-width colon.
    ("fr", "", ":", "\u{a0}:"),
    ("zh-hans", "", ":", "："),
    ("zh-hant", "", ":", "："),
    ("ja", "", ":", "："),
];

/// A language's rows name a concept with the term [`TERMS`] gives it, whatever the English around
/// it says.
#[test]
fn rows_use_the_terms_of_their_language() {
    let wrong: Vec<String> = TERMS
        .iter()
        .filter_map(|(code, context, source, term)| {
            let shown = tr_ctx(lang(code), context, source);
            (shown != *term).then(|| format!("{code}: {source:?} shows {shown:?}, not {term:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{} rows use the wrong term:\n{}", wrong.len(), wrong.join("\n"));
}

/// The PDF/X bleed warning names the check box to turn on as the dialogs label it.
#[test]
fn the_bleed_warning_names_its_check_box_as_labeled() {
    use vectorcraft_engine::cmd::fileio::pdf::BLEED_LEFT_OUT;
    for code in ["nl", "bg", "vi", "tr", "ca", "nb", "da", "ko", "ta"] {
        let label = tr(lang(code), "Use document bleed settings");
        let shown = message(lang(code), BLEED_LEFT_OUT);
        assert_ne!(shown, BLEED_LEFT_OUT, "{code} translates the warning");
        assert!(shown.contains(label), "{code}: {shown:?} names {label:?}");
    }
}

/// The warning about art that stops short of the bleed calls the bleed what its label does, for one
/// object and for several.
#[test]
fn the_short_of_bleed_warning_names_the_bleed_as_labeled() {
    use vectorcraft_engine::cmd::fileio::pdf::short_of_bleed_warning;
    for code in ["ca", "da", "ko", "ta", "tr"] {
        let label = tr(lang(code), "Bleed").to_lowercase();
        for n in [1, 2] {
            let english = short_of_bleed_warning(n).expect("a warning for some objects");
            let shown = message(lang(code), &english);
            assert_ne!(shown, english, "{code} translates the warning");
            assert!(shown.to_lowercase().contains(&label), "{code}: {shown:?} names {label:?}");
        }
    }
}

/// The message about paper too small for the bleed calls the bleed what its label does.
#[test]
fn the_paper_size_message_names_the_bleed_as_labeled() {
    let english = "Artboard 1 doesn't fit the paper with its bleed and marks";
    for code in ["hi", "nb", "da", "ko", "ta"] {
        let label = tr(lang(code), "Bleed").to_lowercase();
        let shown = message(lang(code), english);
        assert_ne!(shown, english, "{code} translates the message");
        assert!(shown.to_lowercase().contains(&label), "{code}: {shown:?} names {label:?}");
    }
}

/// Strings of the features' dialogs and panels by family; every language but English has a row for
/// each, so no feature ships with a gap in one catalog. [`untranslated_report`] lists the rest.
const UI_STRINGS: &[(&str, &[&str])] = &[
    (
        "font height reference",
        &["Show Font Height Options", "Hide Font Height Options", "Set Font Height Reference", "Em Box", "Cap Height", "x-Height", "ICF Box"],
    ),
    ("attributes panel options", &["Attributes Panel Options", "Number of Recent URLs:"]),
    (
        "proof setup",
        &[
            "Proof Setup",
            "Device to Simulate:",
            "Preserve CMYK Numbers",
            "Preserve RGB Numbers",
            "Rendering intent:",
            "Simulate Paper Color",
            "Simulate Black Ink",
            "Save…",
            "Load…",
        ],
    ),
    (
        "print color management notes",
        &[
            "Composite colors are converted to it; separations separate with it when it is a CMYK profile.",
            "How colors outside the press's gamut are separated.",
            "CMYK colors print with their own values; off, they go through the color settings too.",
        ],
    ),
    ("nature icons library", &["Nature Icons", "Leaf", "Flower", "Tree", "Mountain", "Wave"]),
    ("objects on path", &["Detach", "Detach Object from Path"]),
    (
        "document info image details",
        &[
            "{format}; {size}; {detail}",
            "{x} × {y} ppi",
            "resolution unavailable",
            "estimated memory {memory}",
            "memory unavailable",
            "Unknown format",
        ],
    ),
    (
        "type preferences",
        &[
            "Start Lists From Typed Markers",
            "Show Character Alternates",
            "Click to replace",
            "Show all alternates in the Glyphs panel",
            "Low-Latency Drawing",
        ],
    ),
    ("rearrange selected artboards", &["Rearrange…", "Selected Artboards: {n}"]),
    ("fonts panel", &["Allow font downloads?", "Install {family}", "Make available to all apps", "Category", "Install", "Source"]),
];

#[test]
fn strings_the_ui_shows_are_in_every_complete_catalog() {
    let mut missing = vec![];
    for (family, keys) in UI_STRINGS {
        for lang in translated() {
            missing.extend(keys.iter().filter(|key| !has(lang, key)).map(|key| format!("{}: {family}: {key}", lang.code())));
        }
    }
    assert!(missing.is_empty(), "{} rows missing:\n{}", missing.len(), missing.join("\n"));
}

/// (English message, the languages that translate it (empty: every language but English), a text
/// the translation keeps, a text of the English it leaves out).
const MESSAGES: &[(&str, &[&str], &str, &str)] = &[
    ("Packaged 1 file in /out/card Folder", &[], "/out/card", "Packaged"),
    ("Packaged 3 files", &[], "", "Packaged"),
    (crate::dialogs::rearrange_artboards::PLACE_HINT, &[], "", "Click on the canvas"),
    ("Packaged 1 file (fonts not copied: Mono) in /out/card (draft) v2", &[], "Mono", "Packaged"),
    ("command `object.group` is not available right now: nothing selected", &["es"], "`object.group`", "nothing selected"),
];

/// A message is shown in each language with its names kept and its English parts translated, and
/// a count takes the language's plural form.
#[test]
fn messages_translate_in_every_complete_language() {
    let mut wrong = vec![];
    for (english, codes, kept, gone) in MESSAGES {
        assert_eq!(message(Lang::EN, english), *english);
        let languages: Vec<Lang> = if codes.is_empty() { translated() } else { codes.iter().map(|c| lang(c)).collect() };
        for lang in languages {
            let shown = message(lang, english);
            if shown == *english || !shown.contains(kept) || shown.contains(gone) {
                wrong.push(format!("{}: {english:?} shows {shown:?}", lang.code()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A count picks its form; the path keeps its whole text.
    let saved = |n: usize| crate::io::saved_status("/out/art with notes.pdf", &serde_json::json!({ "warnings": vec!["a note"; n] }));
    assert_eq!(message(lang("de"), &saved(1)), "/out/art with notes.pdf mit 1 Hinweis gespeichert: a note");
    assert_eq!(message(lang("de"), &saved(2)), "/out/art with notes.pdf mit 2 Hinweisen gespeichert: a note");
}

/// The messages on art that an `.ai` file holds and the reader leaves out show the kinds in their list, and the list
/// itself, in the interface language. Operators stay as written. A kind without a row, and a list with an entry that is no
/// kind, stay in English.
#[test]
fn unread_art_messages_translate_the_kinds() {
    let rows = "@msg\tit has {_1}, which VectorCraft doesn't read from it yet\tEnthält {_1}.\n\
                @msg\tthe file's layers weren't read ({why}): they hold the art of its page\tEbenen fehlen ({why})\n\
                @msg\thidden layers have art this can't read ({kinds}), left out of them\tVerborgen: {kinds}\n\
                @msg\tart VectorCraft can't read from the file yet is left out ({kinds})\tAusgelassen: {kinds}\n\
                @msgplural\tart VectorCraft can't read from the file yet is left out ({kinds}, {n} more)|\
                art VectorCraft can't read from the file yet is left out ({kinds}, {n} more)\t\
                Ausgelassen: {kinds} + {n}|Ausgelassen: {kinds} + {n}\n\
                unread-kind\topacity masks\tDeckkraftmasken\n\
                unread-kind\topacity masks without readable art\tMasken ohne Grafik\n\
                unread-kind\tplaced files\tPlatzierte Dateien\n\
                unread-kind\twhole blends and masked objects with symbols that are left out\tAngleichungen und Masken\n\
                unread-kind\toperators VectorCraft doesn't know ({ops})\tunbekannte Operatoren ({ops})\n\
                unread-kind\tart in a part of the file that VectorCraft doesn't know (`{type}`)\tunbekannter Teil (`{type}`)\n\
                variable-list-two\t{0}, {1}\t{0} und {1}\n\
                variable-list-middle\t{0}, {1}\t{0}; {1}\n\
                variable-list-end\t{0}, {1}\t{0} sowie {1}";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    for (english, shown) in [
        ("it has placed files, which VectorCraft doesn't read from it yet", "Enthält Platzierte Dateien."),
        ("it has symbols, which VectorCraft doesn't read from it yet", "Enthält symbols."),
        (
            "it has opacity masks without readable art and placed files, which VectorCraft doesn't read from it yet",
            "Enthält Masken ohne Grafik und Platzierte Dateien.",
        ),
        (
            "it has opacity masks, operators VectorCraft doesn't know (`Xx`, `y)`) and placed files, which VectorCraft doesn't read from it yet",
            "Enthält Deckkraftmasken; unbekannte Operatoren (`Xx`, `y)`) sowie Platzierte Dateien.",
        ),
        (
            "it has operators VectorCraft doesn't know (`x`)y`) and placed files, which VectorCraft doesn't read from it yet",
            "Enthält unbekannte Operatoren (`x`)y`) und Platzierte Dateien.",
        ),
        (
            "it has placed files and whole blends and masked objects with symbols that are left out, which VectorCraft doesn't read from it yet",
            "Enthält Platzierte Dateien und Angleichungen und Masken.",
        ),
        (
            "it has art in a part of the file that VectorCraft doesn't know (`ArtFrob`) and placed files, which VectorCraft doesn't read from it yet",
            "Enthält unbekannter Teil (`ArtFrob`) und Platzierte Dateien.",
        ),
        ("it has placed files and new things, which VectorCraft doesn't read from it yet", "Enthält placed files and new things."),
        ("hidden layers have art this can't read (`Xx`, placed files), left out of them", "Verborgen: `Xx` und Platzierte Dateien"),
        ("hidden layers have art this can't read (`x`y`, placed files), left out of them", "Verborgen: `x`y` und Platzierte Dateien"),
        (
            "art VectorCraft can't read from the file yet is left out (opacity masks, placed files)",
            "Ausgelassen: Deckkraftmasken und Platzierte Dateien",
        ),
        (
            "art VectorCraft can't read from the file yet is left out (`Xx`, opacity masks, placed files, 2 more)",
            "Ausgelassen: `Xx`; Deckkraftmasken; Platzierte Dateien + 2",
        ),
        (
            "the file's layers weren't read (it has placed files, which VectorCraft doesn't read from it yet): they hold the art of its page",
            "Ebenen fehlen (Enthält Platzierte Dateien.)",
        ),
    ] {
        assert_eq!(message_in(&catalog, de, english), shown);
        assert_eq!(message_in(&catalog, Lang::EN, english), english);
    }
    assert_eq!(unread_kinds(&catalog, de, "`x`)y`", false).as_deref(), Some("`x`)y`"));

    // Without rows for the list, an English list keeps its form.
    for list in ["opacity masks, symbols and placed files", "opacity masks, placed files", "placed files"] {
        assert_eq!(unread_kinds(&catalog, Lang::EN, list, false).as_deref(), Some(list));
    }
    for list in ["", "opacity masksand symbols", "placed files, ", "`Xx", "operators VectorCraft doesn't know (Xx)"] {
        assert_eq!(unread_kinds(&catalog, de, list, false), None, "{list:?}");
    }
}

/// The warnings of what a library's text item does not keep show the names in their list, and the list
/// itself, in the interface language. A name without a row and a list of another form stay in English.
#[test]
fn text_item_warnings_translate_the_lost_settings() {
    let rows = "@msg\tThe text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings.\t\
                Fehlt: {lost}. Als Grafik ablegen.\n\
                @msg\tThe text item does not keep its object's {lost}. Add all frames of the text as a graphic to keep its look and settings.\t\
                Fehlt: {lost}. Alle Rahmen als Grafik ablegen.\n\
                @msg\tthe text item does not keep the {lost} of its object, groups and layers\tFehlt beim Speichern: {lost}\n\
                @msg\tSaved {path} with {n} note: {first}\t{path} mit {n} Hinweis gespeichert: {first}\n\
                text-item-loss\teffects\tEffekte\n\
                text-item-loss\tfills\tFüllungen\n\
                variable-list-two\t{0}, {1}\t{0} und {1}\n\
                variable-list-end\t{0}, {1}\t{0} sowie {1}";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    for (lost, shown) in [
        ("fills", "Füllungen"),
        ("effects and fills", "Effekte und Füllungen"),
        ("effects, transparency and fills", "Effekte, transparency sowie Füllungen"),
        ("effects, fills", "effects, fills"),
    ] {
        let warning = format!("The text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings.");
        assert_eq!(message_in(&catalog, de, &warning), format!("Fehlt: {shown}. Als Grafik ablegen."));
        assert_eq!(message_in(&catalog, Lang::EN, &warning), warning);
        let warning =
            format!("The text item does not keep its object's {lost}. Add all frames of the text as a graphic to keep its look and settings.");
        assert_eq!(message_in(&catalog, de, &warning), format!("Fehlt: {shown}. Alle Rahmen als Grafik ablegen."));
    }

    let warning = "the text item does not keep the effects and fills of its object, groups and layers";
    let saved = crate::io::saved_status("Type to its library", &serde_json::json!({ "warnings": [warning] }));
    let shown = "Fehlt beim Speichern: Effekte und Füllungen";
    assert_eq!(note_in(&catalog, de, warning), shown);
    assert_eq!(message_in(&catalog, de, &saved), format!("Type to its library mit 1 Hinweis gespeichert: {shown}"));
    assert_eq!(message_in(&catalog, Lang::EN, &saved), saved);
}

#[test]
fn a_missing_glyph_warning_uses_the_catalogs_count_only_plural_forms() {
    let load = |rows| {
        let (catalog, problems) = I18n::from_owned([("de".into(), String::new(), rows)], &["de"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(catalog.check_all().is_empty());
        let de = catalog.from_code("de").expect("German offered in the fixture");
        (catalog, de)
    };
    let obsolete = concat!(
        "@msg\ttextFont: the font has no glyph for {kept} {noun} font because Missing Glyph Protection is on\t",
        "textFont: In der gewählten Schrift fehlen Glyphen für {kept} {noun}."
    );
    let one = "textFont: the font has no glyph for {n} character, which keeps its font because Missing Glyph Protection is enabled";
    let other = "textFont: the font has no glyph for {n} characters, which keep their font because Missing Glyph Protection is enabled";
    let translated_one = concat!(
        "textFont: {n} Zeichen behält seine bisherige Schrift, da in der gewählten Schrift eine Glyphe fehlt ",
        "und der Schutz vor fehlenden Glyphen aktiv ist."
    );
    let translated_other = concat!(
        "textFont: {n} Zeichen behalten ihre bisherige Schrift, da in der gewählten Schrift Glyphen fehlen ",
        "und der Schutz vor fehlenden Glyphen aktiv ist."
    );
    let (legacy, legacy_de) = load(obsolete.to_owned());
    let previously = "textFont: the font has no glyph for 1 character, which keeps its font because Missing Glyph Protection is on";
    assert_eq!(legacy.message(legacy_de, previously), "textFont: In der gewählten Schrift fehlen Glyphen für 1 character, which keeps its.");
    let (updated, de) = load(format!("{obsolete}\n@msgplural\t{one}|{other}\t{translated_one}|{translated_other}"));
    for (source, translation, count) in [(one, translated_one, "1"), (other, translated_other, "2")] {
        let english = source.replace("{n}", count);
        assert_eq!(legacy.message(legacy_de, &english), english, "the obsolete capture no longer matches");
        assert_eq!(updated.message(Lang::EN, &english), english);
        assert_eq!(updated.message(de, &english), translation.replace("{n}", count));
    }
}

/// On the web a language is offered only when a face draws each of its scripts: Latin, Cyrillic
/// and Greek always, any other script only with a face tagged with it (the union tags `Jpan` and
/// `Kore` count for their parts). Chinese needs a Chinese face: Simplified a `Hans` one, Traditional
/// a `Hant` or `Hans` one. Every other build offers every language.
#[test]
fn web_offers_a_language_only_when_its_scripts_have_a_face() {
    let codes = |web, faces: &[&[&str]]| {
        let (i18n, problems) = I18n::from_owned(unpacked(), &offered_codes(web, faces));
        assert!(problems.is_empty(), "{problems:?}");
        i18n.languages().into_iter().map(|l| i18n.code(l).to_string()).collect::<Vec<_>>()
    };
    let has = |list: &[String], code: &str| list.iter().any(|c| c == code);
    let bare = codes(true, &[]);
    for code in ["de", "ru", "el"] {
        assert!(has(&bare, code), "{code}: drawn by the interface's own faces: {bare:?}");
    }
    for code in ["gu", "hi", "ja", "ko"] {
        assert!(!has(&bare, code), "{code}: no face draws it: {bare:?}");
    }
    let gujarati = codes(true, &[&["Gujr"]]);
    assert!(has(&gujarati, "gu") && !has(&gujarati, "hi"), "{gujarati:?}");
    let japanese = codes(true, &[&["Jpan", "Latn"]]);
    assert!(has(&japanese, "ja") && !has(&japanese, "ko"), "Korean needs Hangul too: {japanese:?}");
    let korean = codes(true, &[&["Hang", "Kore"]]);
    assert!(has(&korean, "ko"));
    for code in ["zh-hans", "zh-hant"] {
        assert!(!has(&japanese, code), "{code}: a Japanese face lacks Chinese characters: {japanese:?}");
        assert!(!has(&korean, code), "{code}: so does a Korean one: {korean:?}");
    }
    let simplified = codes(true, &[&["Hans", "Latn"]]);
    assert!(has(&simplified, "zh-hans") && has(&simplified, "zh-hant") && !has(&simplified, "ja"), "Japanese needs kana too: {simplified:?}");
    for tag in ["Hant", "Hant-HK"] {
        let traditional = codes(true, &[&[tag]]);
        assert!(has(&traditional, "zh-hant") && !has(&traditional, "zh-hans"), "{tag}: {traditional:?}");
    }
    let native = codes(false, &[]);
    for code in ["gu", "hi", "ja"] {
        assert!(has(&native, code), "{code}: the desktop falls back to installed fonts: {native:?}");
    }
    assert!(!has_face_for("lo", &[]));
    assert!(!has_face_for("lo", &[&["Thai"]]), "a Thai face does not draw Lao");
    assert!(has_face_for("lo", &[&["Laoo"]]));
}

/// The web build embeds its Japanese interface face and serves the other interface faces (the
/// `startup`, `demand` and `background+interface` lines of `crates/text/web-fonts.txt`). With those,
/// it offers every language the craft-fonts checkout has faces for, including Korean, Gujarati, Lao, Hebrew and Chinese where
/// the checkout has one. An older checkout that lacks a face leaves that language out on the web only.
#[test]
fn web_serves_a_face_for_every_offered_language() {
    let has = |script: &str| vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script(script));
    if !has("Jpan") {
        eprintln!("skipped: built without craft-fonts");
        return;
    }
    let mut web: Vec<&[&str]> = vectorcraft_text::WEB_FONTS.iter().filter(|w| w.interface).map(|w| w.scripts).collect();
    web.push(&["Jpan"]);
    for (code, script) in [("ko", "Kore"), ("gu", "Gujr"), ("lo", "Laoo"), ("he", "Hebr"), ("zh-hans", "Hans"), ("zh-hant", "Hans")] {
        if has(script) {
            assert!(has_face_for(code, &web), "{code}: the checkout has a {script} face, but the web does not serve it");
        }
    }
    let checkout: Vec<&[&str]> = vectorcraft_text::CRAFT_FONTS.iter().map(|f| f.scripts).collect();
    let drawable: Vec<_> = offered_codes(false, &[]).into_iter().filter(|code| has_face_for(code, &checkout)).collect();
    assert_eq!(offered_codes(true, &web), drawable);
}

/// Persian is offered in the picker by its own name, on the desktop and on the web, a saved `fa`
/// preference restores it, and the system locales of Iran and Afghanistan select it.
#[test]
fn persian_is_offered_and_a_saved_preference_restores_it() {
    let fa = lang("fa");
    assert_eq!(fa.name(), "فارسی");
    assert!(Lang::for_picker().contains(&fa));
    assert!(offered_codes(true, &[&["Arab"]]).contains(&"fa") && offered_codes(false, &[]).contains(&"fa"));
    let saved: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::json!({ "interfaceLanguage": "fa" })).unwrap();
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.prefs = saved;
    assert_eq!(app.ui_language(), fa);
    assert_eq!(tr(fa, "Layers"), "لایه‌ها");
    for tag in ["fa", "FA", "fa-IR", "fa_IR.UTF-8", "fa-AF"] {
        assert_eq!(shared().match_tag(tag), Some(fa), "{tag}");
    }
}

/// Lao is offered in the picker by its own name, on the web only with a Lao face to draw it, a saved
/// `lo` preference restores it, and the system locale of Laos selects it.
#[test]
fn lao_is_offered_and_a_saved_preference_restores_it() {
    let lo = lang("lo");
    assert_eq!(lo.name(), "ພາສາລາວ");
    assert!(Lang::for_picker().contains(&lo));
    assert!(offered_codes(false, &[]).contains(&"lo"));
    assert!(offered_codes(true, &[&["Laoo"]]).contains(&"lo") && !offered_codes(true, &[&["Thai"]]).contains(&"lo"));
    let saved: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::json!({ "interfaceLanguage": "lo" })).unwrap();
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.prefs = saved;
    assert_eq!(app.ui_language(), lo);
    assert_eq!(tr(lo, "All Tools"), "ເຄື່ອງມືທັງໝົດ");
    for tag in ["lo", "LO", "lo-LA", "lo_LA.UTF-8"] {
        assert_eq!(shared().match_tag(tag), Some(lo), "{tag}");
    }
}

/// Lao has one plural form: a message with a count shows the same text for one file and for several.
#[test]
fn lao_messages_with_a_count_use_one_form() {
    let lo = lang("lo");
    for n in [1, 3] {
        let message = msg_n(n, "{n} linked file not found", "{n} linked files not found", &[]);
        assert_eq!(shared().message(lo, &message), format!("ບໍ່ພົບໄຟລ໌ທີ່ເຊື່ອມໂຍງ {n} ໄຟລ໌"));
    }
}

/// Lao labels that named another thing: Knife read as Scissors, Release Selection as Deselect, an
/// artboard as a workspace, and the Help menu by a name the menu bar does not show.
#[test]
fn lao_labels_name_what_they_open() {
    let lo = lang("lo");
    assert_ne!(tr(lo, "Release Selection"), tr(lo, "Deselect"));
    assert!(!tr(lo, "Scissors Tool").ends_with(tr(lo, "Knife")));
    assert!(tr(lo, "Use Artboards").ends_with(tr(lo, "Artboard")));
    assert!(tr(lo, "Layer Options").ends_with(tr(lo, "Layer")));
    assert_eq!(tr(lo, "Help › Search Commands…"), format!("{} › {}", tr(lo, "Help"), tr(lo, "Search Commands…")));
    let place = format!("{} › {}", tr(lo, "File"), tr(lo, "Place…"));
    assert!(tr(lo, "File › Place… brings in an image, linked or embedded.").starts_with(&place));
}

/// A numbered built-in name shows its name before the number translated and the number as it
/// is; a name with a row of its own uses that row, and any other name comes back unchanged.
#[test]
fn numbered_labels_translate_the_name_before_the_number() {
    let fr = lang("fr");
    assert_eq!(numbered_label(fr, "Grays"), tr(fr, "Grays"));
    assert_ne!(tr(fr, "Grays"), "Grays");
    assert_eq!(numbered_label(fr, "Grays 12"), format!("{} 12", tr(fr, "Grays")));
    for kept in ["K=35", "#33cc99", "Grays x", "Grays ", "Not A Catalog Name 3"] {
        assert_eq!(numbered_label(fr, kept), kept);
    }
    assert_eq!(numbered_label(Lang::EN, "Grays 12"), "Grays 12");
}

/// Arabic is offered: the picker lists it, a saved `ar` preference selects it, and its catalog
/// counts as complete. The web offers it only with an Arabic face to draw it, as Gujarati.
#[test]
fn arabic_is_offered_and_a_saved_preference_restores_it() {
    let ar = Lang::from_code("ar").expect("Arabic is offered");
    assert!(Lang::for_picker().contains(&ar));
    assert_eq!(Lang::from_pref("ar"), ar);
    assert!(ar.complete_menus());
    assert_eq!(tr(ar, "Layers"), "الطبقات");
    assert!(offered_codes(false, &[]).contains(&"ar"));
    assert!(!offered_codes(true, &[&["Gujr", "Jpan", "Hang"]]).contains(&"ar"));
    assert!(offered_codes(true, &[&["Arab"]]).contains(&"ar"));
}

/// On the web, a language whose served face failed to load is not offered: the picker leaves it
/// out and a saved preference for it opens in English. A later load offers it again.
#[test]
fn web_stops_offering_a_language_whose_face_failed_to_load() {
    let (gu, ar) = (lang("gu"), lang("ar"));
    const GUJR: &str = "test://served/gujarati-face";
    const ARAB: &str = "test://served/arabic-face";
    let served: [(&str, &[&str]); 2] = [(GUJR, &["Gujr"]), (ARAB, &["Arab"])];
    let faces = loaded_served(served);
    assert!(drawable(gu, true, &faces) && drawable(ar, true, &faces));
    note_served_face(GUJR, false);
    note_served_face(GUJR, false);
    let faces = loaded_served(served);
    assert!(!drawable(gu, true, &faces), "Gujarati's only face failed to load");
    assert!(drawable(ar, true, &faces));
    assert!(drawable(gu, false, &faces), "the desktop does not depend on served faces");
    let now = |l: Lang| drawable(l, true, &faces);
    assert!(!picker_languages(now).contains(&gu));
    assert!(picker_languages(now).contains(&ar));
    assert_eq!(pref_language("gu", now), Lang::EN);
    assert_eq!(pref_language("ar", now), ar);
    note_served_face(ARAB, false);
    assert!(!drawable(ar, true, &loaded_served(served)));
    note_served_face(GUJR, true);
    note_served_face(GUJR, true);
    let faces = loaded_served(served);
    assert!(drawable(gu, true, &faces), "a later load offers it again");
    assert!(!drawable(ar, true, &faces), "another failed face stays unavailable");
    assert_eq!(pref_language("gu", |l| drawable(l, true, &faces)), gu);
    note_served_face(ARAB, true);
}

/// When the Chinese face fails to load on the web, a saved Chinese preference opens in English
/// rather than with the Japanese face's part of the characters, and Japanese stays available.
#[test]
fn web_chinese_waits_for_the_chinese_face_beside_a_japanese_one() {
    let (hans, hant, ja) = (lang("zh-hans"), lang("zh-hant"), lang("ja"));
    const HANS: &str = "test://served/chinese-face";
    const JPAN: &str = "test://served/japanese-face";
    let served: [(&str, &[&str]); 2] = [(JPAN, &["Jpan", "Latn"]), (HANS, &["Hans", "Latn"])];
    let resolved = |pref: &str| {
        let faces = loaded_served(served);
        pref_language(pref, |l| drawable(l, true, &faces))
    };
    assert_eq!([resolved("zh-hans"), resolved("zh-hant"), resolved("ja")], [hans, hant, ja]);
    note_served_face(HANS, false);
    assert_eq!([resolved("zh-hans"), resolved("zh-hant"), resolved("ja")], [Lang::EN, Lang::EN, ja]);
    note_served_face(HANS, true);
    assert_eq!([resolved("zh-hans"), resolved("zh-hant")], [hans, hant]);
}

/// A failed face is retried through a text of each language that needs it: a failed Korean face
/// does not ask for the Chinese one, nor the other way round. While the Korean face fails, Korean
/// counts as drawn once the Chinese face, which has Hangul, has loaded in this context.
#[test]
fn a_failed_korean_or_chinese_face_is_retried_alone() {
    use craft::ui::fonts::ServedFace;
    const KORE: &str = "test://retried/korean-face";
    const HANS: &str = "test://retried/chinese-face";
    // U+4E00 to U+9FFF and U+AC00 to U+D7A3, and the latter alone: each range as the gap before it
    // and its length less one, in unsigned LEB128.
    const HAN_AND_HANGUL: &[u8] = &[0x80, 0x9C, 0x01, 0xFF, 0xA3, 0x01, 0x80, 0x18, 0xA3, 0x57];
    const HANGUL: &[u8] = &[0x80, 0xD8, 0x02, 0xA3, 0x57];
    let face = |url, scripts, coverage| ServedFace { family: "Test", style: "Regular", scripts, index: 0, url, size: 0, integrity: "", coverage };
    let served = [face(KORE, &["Hang", "Kore"], HANGUL), face(HANS, &["Hans", "Latn"], HAN_AND_HANGUL)];
    let (ko, hans, hant) = (lang("ko"), lang("zh-hans"), lang("zh-hant"));
    assert!(!loaded_face_draws(ko, &served), "nothing has loaded yet");

    note_served_face(KORE, false);
    let texts = retry_language_texts(&served);
    assert!(texts.contains(&retry_text(ko)) && !texts.contains(&retry_text(hans)), "{texts:?}");
    assert!(!loaded_face_draws(ko, &served), "the Chinese face has not been fetched");

    note_served_face(HANS, true);
    assert!(loaded_face_draws(ko, &served) && !loaded_face_draws(lang("gu"), &served));
    let context = face_context();
    new_face_context();
    assert_ne!(face_context(), context);
    assert!(!loaded_face_draws(ko, &served), "a new context has no files yet");
    assert!(retry_language_texts(&served).contains(&retry_text(ko)), "the failure stays known");

    note_served_face(KORE, true);
    note_served_face(HANS, false);
    let texts = retry_language_texts(&served);
    assert!(texts.contains(&retry_text(hans)) && texts.contains(&retry_text(hant)) && !texts.contains(&retry_text(ko)), "{texts:?}");
    note_served_face(HANS, true);
    assert!(retry_language_texts(&served).is_empty());
}

/// The web build serves Noto Sans Arabic before the first frame (a `startup` line of
/// `crates/text/web-fonts.txt`), so the web offers Arabic. Checked where the craft-fonts checkout
/// has the face.
#[test]
fn web_offers_arabic_with_the_served_arabic_face() {
    if !vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script("Arab")) {
        eprintln!("skipped: built without craft-fonts, or one without an Arabic face");
        return;
    }
    let mut web: Vec<&[&str]> = vectorcraft_text::WEB_FONTS.iter().filter(|w| w.interface).map(|w| w.scripts).collect();
    web.push(&["Jpan"]);
    assert!(has_face_for("ar", &web), "a served Arabic face counts on the web");
    assert!(offered_codes(true, &web).contains(&"ar"));
    assert!(!has_face_for("ar", &[&["Jpan"]]), "without it, nothing draws Arabic on the web");
}

/// Hebrew is offered in the picker by its own name, a saved `he` preference restores it, the
/// system locales of Israel select it, and the interface takes its right-to-left direction. The
/// web offers it only with a Hebrew face to draw it.
#[test]
fn hebrew_is_offered_and_a_saved_preference_restores_it() {
    let he = lang("he");
    assert_eq!(he.name(), "עברית");
    assert!(Lang::for_picker().contains(&he));
    assert!(he.complete_menus());
    assert!(offered_codes(false, &[]).contains(&"he"));
    assert!(!offered_codes(true, &[&["Arab", "Jpan"]]).contains(&"he"));
    assert!(offered_codes(true, &[&["Hebr"]]).contains(&"he"));
    let saved: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::json!({ "interfaceLanguage": "he" })).unwrap();
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.prefs = saved;
    assert_eq!(app.ui_language(), he);
    assert_eq!(app.ui_direction(), craft::i18n::Direction::Rtl);
    assert_ne!(tr(he, "Layers"), "Layers");
    for tag in ["he", "HE", "he-IL", "he_IL", "he_IL.UTF-8"] {
        assert_eq!(shared().match_tag(tag), Some(he), "{tag}");
    }
}

/// Hebrew counts pick the one, two and other forms of a catalog's plural rows, in plain plural
/// strings and in status messages with a count; the shipped catalog's plural rows are checked
/// against those three forms (`bundled_catalogs_are_consistent`).
#[test]
fn hebrew_plurals_pick_one_two_and_other() {
    assert_eq!(craft::i18n::plural_forms("he"), 3);
    let catalog = "@id\tlanguage.name\tעברית\n@plural\t{n} item|{n} items\tone {n}|two {n}|other {n}\n\
                   @msgplural\t{n} file lost|{n} files lost\tone {n}|two {n}|other {n}\n";
    let (i18n, problems) = I18n::from_owned([("he".to_string(), String::new(), catalog.to_string())], &["he"]);
    assert!(problems.is_empty(), "{problems:?}");
    let he = i18n.from_code("he").expect("he offered in custom instance");
    for (n, want) in [(1, "one 1"), (2, "two 2"), (0, "other 0"), (3, "other 3"), (21, "other 21")] {
        assert_eq!(i18n.trn_plain(he, n, "{n} item", "{n} items"), want, "for n={n}");
        assert_eq!(i18n.message(he, &msg_n(n, "{n} file lost", "{n} files lost", &[])), want, "message for n={n}");
    }
}

#[test]
fn arabic_plural_rule_and_catalog_infrastructure() {
    let (i18n, problems) = I18n::from_owned(unpacked(), &["ar"]);
    assert!(problems.is_empty(), "{problems:?}");
    let ar = i18n.from_code("ar").expect("ar offered in custom instance");
    assert_eq!(i18n.name(ar), "العربية");
    for tag in ["ar", "AR", "ar-SA", "ar_EG", "ar_EG.UTF-8", "ar-AE", "ar-MA"] {
        assert_eq!(i18n.match_tag(tag), Some(ar), "{tag}");
    }
    for (n, want) in [(0, "0 إيداع"), (1, "1 إيداع"), (2, "2 إيداعين"), (3, "3 إيداعات"), (11, "11 إيداعًا"), (100, "100 إيداع")]
    {
        assert_eq!(i18n.trn_plain(ar, n, "{n} commit", "{n} commits"), want, "for n={n}");
    }
}

#[test]
fn current_language_is_a_frame_setting() {
    set_current(ZH());
    assert_eq!(current(), ZH());
    assert_eq!(t("Layers"), "圖層");
    set_current(Lang::EN);
    assert_eq!(current(), Lang::EN);
    assert_eq!(t("Layers"), "Layers");
}

/// Unit tests run on parallel threads, and each one draws in its own language: a language set on
/// another thread (by a test running beside this one) leaves this thread's text in English.
#[test]
fn a_language_set_by_another_test_leaves_this_one_in_english() {
    std::thread::spawn(|| set_current(ZH())).join().unwrap();
    assert_eq!(current(), Lang::EN);
    assert_eq!(t("Layers"), "Layers");
}

/// Every bundled catalog is well-formed, and every id a row names is a command, an effect or a word of the Fonts
/// panel or the font pickers.
#[test]
fn bundled_catalogs_are_consistent() {
    use craft::font_manager::{FontsBrowseWords, FontsPanelWords, picker::FontPickerWords};
    use craft::i18n::WordSet as _;
    let problems = shared().check_all();
    assert!(problems.is_empty(), "{problems:#?}");
    for (code, _, app) in unpacked() {
        for line in app.lines() {
            let mut columns = line.split('\t');
            let (Some("@id"), Some(id)) = (columns.next(), columns.next()) else { continue };
            // A command id, or an effect id: Effect menu items share `effect.apply` /
            // `effect.dialog`, so the effect's own id is what tells them apart.
            let known = id == "language.name"
                || crate::menus::UI_COMMANDS.iter().any(|c| c.0 == id)
                || vectorcraft_engine::cmd::command_specs().iter().any(|c| c.id == id)
                || vectorcraft_effects::effect_catalog().iter().any(|e| e.id == id)
                || FontsBrowseWords::word(id).is_some()
                || FontsPanelWords::word(id).is_some()
                || FontPickerWords::word(id).is_some();
            assert!(known, "{code}: unknown id {id:?}");
        }
    }
}

/// A catalog column with its `\n`, `\t` and `\\` escapes read.
fn unescaped(column: &str) -> String {
    let mut out = String::with_capacity(column.len());
    let mut chars = column.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// A translated message starts and ends with whitespace only where its English does, so a status
/// message is not shown with a stray space.
#[test]
fn message_translations_keep_their_english_edges() {
    let mut wrong = Vec::new();
    for (code, _, catalog) in unpacked() {
        for line in catalog.lines() {
            let mut columns = line.splitn(3, '\t');
            let (Some(ctx @ ("@msg" | "@msgplural")), Some(src), Some(tr)) = (columns.next(), columns.next(), columns.next()) else { continue };
            let (src, tr) = (unescaped(src), unescaped(tr));
            let plural = ctx == "@msgplural";
            let sources: Vec<&str> = if plural { src.split('|').collect() } else { vec![src.as_str()] };
            let forms: Vec<&str> = if plural { tr.split('|').collect() } else { vec![tr.as_str()] };
            for (i, form) in forms.into_iter().enumerate() {
                let english = sources.get(i).or(sources.last()).copied().unwrap_or_default();
                let lead = form.starts_with(char::is_whitespace) && !english.starts_with(char::is_whitespace);
                let trail = form.ends_with(char::is_whitespace) && !english.ends_with(char::is_whitespace);
                if lead || trail {
                    wrong.push(format!("{code}: {src:?} -> {form:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} message translations add whitespace at an edge:\n{}", wrong.len(), wrong.join("\n"));
}

/// The engine learns the language the UI is drawn in each frame: new type takes the Japanese
/// defaults while it is Japanese (#432). A Japanese frame draws in Japanese on this test's thread
/// only: the tests running beside it on other threads still draw in English.
#[test]
fn the_engine_follows_the_interface_language() {
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut crate::VectorcraftApp| {
        ctx.run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx())).textures_delta.clear();
    };
    frame(&mut app);
    assert_eq!(app.session.ui_language.as_deref(), Some("en"), "tests resolve `auto` to English");
    assert!(!app.session.japanese_interface());
    app.session.prefs.interface_language = "ja".into();
    frame(&mut app);
    assert_eq!(app.session.ui_language.as_deref(), Some("ja"));
    assert!(app.session.japanese_interface());
    assert_eq!(current().code(), "ja");
    // A test running beside this one on another thread still draws in English.
    assert_eq!(std::thread::spawn(|| (current(), t("Layers"))).join().unwrap(), (Lang::EN, "Layers"));
    // With the preference back on `auto`, the next frame hands the engine `en` again.
    app.session.prefs.interface_language = "auto".into();
    frame(&mut app);
    assert_eq!(app.session.ui_language.as_deref(), Some("en"));
    assert!(!app.session.japanese_interface());
    assert_eq!(current(), Lang::EN);
}

/// `app.language` sets the `interfaceLanguage` preference, which is what persists; the checked
/// item follows the preference, and a bad code is an error, not a change.
#[test]
fn language_command_sets_the_preference() {
    use crate::menus::{checked, run_ui_command};
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert_eq!(checked(&app, "app.language", &serde_json::json!({"lang": "auto"})), Some(true));
    run_ui_command(&mut app, "app.language", &serde_json::json!({"lang": "ja"})).unwrap().unwrap();
    assert_eq!(app.session.prefs.interface_language, "ja");
    assert_eq!(app.ui_language(), Lang::from_code("ja").unwrap());
    assert_eq!(checked(&app, "app.language", &serde_json::json!({"lang": "ja"})), Some(true));
    assert_eq!(checked(&app, "app.language", &serde_json::json!({"lang": "auto"})), Some(false));
    assert_eq!(checked(&app, "app.language", &serde_json::json!({"lang": "zh-hant"})), Some(false));
    let err = run_ui_command(&mut app, "app.language", &serde_json::json!({"lang": "xx"})).unwrap().unwrap_err();
    assert!(err.contains("auto") && err.contains("zh-hant"), "{err}");
    assert_eq!(app.session.prefs.interface_language, "ja");
    run_ui_command(&mut app, "app.language", &serde_json::json!({"lang": "auto"})).unwrap().unwrap();
    assert_eq!(app.session.prefs.interface_language, "auto");
    assert_eq!(checked(&app, "app.language", &serde_json::json!({"lang": "auto"})), Some(true));
    // Every registered language is in the Mac App menu's Language, by its own name (the in-window
    // bar has no Language menu).
    crate::menus::model::refresh(&mut app, &crate::testing::ui_context());
    let layout = craft::menu::mac_layout(&app.menus.bar, &crate::menus::native::options());
    let app_menu = layout.bar.menus.into_iter().find(|m| m.title == "VectorCraft").expect("App menu");
    fn items(nodes: &[crate::menus::Node], out: &mut Vec<String>) {
        for n in nodes {
            match n {
                crate::menus::Node::Item(it) if it.command.id == "app.language" => out.push(it.label.clone()),
                crate::menus::Node::Submenu { children, .. } => items(children, out),
                _ => {}
            }
        }
    }
    let mut labels = vec![];
    items(&app_menu.children, &mut labels);
    for l in Lang::all() {
        assert!(labels.iter().any(|x| x == l.name()), "{} missing from {labels:?}", l.code());
    }
}

/// Every `tl!("…")` and `tl_later!("…")` literal and every literal given to `tr` ([`tr_literals_in`]) in the sources of
/// this crate and of the dialogs' crate, inline test modules aside, and the browser app's ([`web_templates`]).
pub fn tl_literals() -> std::collections::BTreeSet<String> {
    let mut literals = std::collections::BTreeSet::new();
    for code in interface_sources() {
        literals.extend(tl_literals_in(&code));
        literals.extend(tr_literals_in(&code));
    }
    literals.extend(web_templates());
    literals
}

/// The templates of the browser app's statuses that a plain row translates before a file's name goes in
/// (`apps/vectorcraft-web/src/read_budget.rs`).
fn web_templates() -> Vec<String> {
    let web = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../apps/vectorcraft-web/src");
    let files = rust_sources(vec![web]);
    let calls =
        |code: &str| calls_of(&without_comments(code), "translate").iter().filter_map(|args| literal_argument(args.first()?)).collect::<Vec<_>>();
    files.iter().flat_map(|(_, code)| calls(code)).collect()
}

/// The catalog keys (`one|other`) of the English plural forms given to `trn` in the sources [`tl_literals`] reads.
fn plural_literals() -> std::collections::BTreeSet<String> {
    interface_sources().iter().flat_map(|code| plural_literals_in(code)).collect()
}

/// The sources of this crate and of the dialogs' crate without their test code. The crates' `lib.rs` files, which
/// declare the macros, are left out.
fn interface_sources() -> Vec<String> {
    let dir = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR"));
    let files = rust_sources(vec![dir.join("src"), dir.join("../ui-dialogs/src")]);
    files.into_iter().filter(|(path, _)| !path.ends_with("lib.rs")).map(|(_, code)| code).collect()
}

/// The path and the text of each Rust file in `dirs` and the folders in them, without inline test modules. Test files and
/// `tests` folders are left out.
fn rust_sources(dirs: Vec<std::path::PathBuf>) -> Vec<(std::path::PathBuf, String)> {
    let mut files = vec![];
    let mut stack = dirs;
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") && !name.starts_with("tests") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                files.push((path, without_test_modules(&text)));
            }
        }
    }
    files
}

/// The arguments of each call of the function or closure `name`, or of the method `self.name`, in `code`, which holds no
/// comments. A method of any other value and a longer name that ends in `name` are not calls of it.
fn calls_of<'a>(code: &'a str, name: &str) -> Vec<Vec<&'a str>> {
    let call = format!("{name}(");
    let starts = code.match_indices(&call).filter(|&(at, _)| {
        let before = code[..at].strip_suffix("self.").unwrap_or(&code[..at]);
        !before.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
    });
    let mut calls: Vec<_> = starts.map(|(at, call)| arguments(&code[at + call.len()..])).collect();
    // rustfmt ends the arguments with a comma where it puts each on its own line.
    for args in &mut calls {
        args.pop_if(|last| last.is_empty());
    }
    calls
}

/// The text of `arg` when it is one string literal and nothing else.
fn literal_argument(arg: &str) -> Option<String> {
    if !arg.starts_with('"') {
        return None;
    }
    literal_at(arg, 0).filter(|&(_, end, _)| end == arg.len())?.2
}

/// The text of each literal that `code` gives to [`tr`]: `tr(lang, "…")`, or `tr("…")` and `self.tr("…")` where a
/// closure or a view holds the language.
fn tr_literals_in(code: &str) -> Vec<String> {
    let code = without_comments(code);
    let texts = calls_of(&code, "tr").into_iter().filter_map(|args| match args[..] {
        [text] | [_, text] => literal_argument(text),
        _ => None,
    });
    texts.collect()
}

/// The catalog key (`one|other`) of each pair of literals that `code` gives to [`trn`].
fn plural_literals_in(code: &str) -> Vec<String> {
    let code = without_comments(code);
    let keys = calls_of(&code, "trn").into_iter().filter_map(|args| match args[..] {
        [_, _, one, other] => Some(format!("{}|{}", literal_argument(one)?, literal_argument(other)?)),
        _ => None,
    });
    keys.collect()
}

/// A literal given to `tr` is read with the language or without it, on one line or over several. Text that is not one
/// literal, another function whose name ends in `tr`, and a comment are not read.
#[test]
fn the_tr_scan_reads_the_literals_given_to_tr() {
    let code = r#"
        tr("In a closure");
        crate::i18n::tr(lang, "With a language");
        i18n::tr(app.ui_language(), "Over (two), lines");
        tr(
            lang,
            "On its own line",
        );
        self.tr("In a view");
        tr(label);
        tr(lang, "Not only " + rest);
        tr_ctx(lang, "context", "In a context");
        str("Another function");
        shape.tr("A method");
        // tr("In a comment")
    "#;
    assert_eq!(tr_literals_in(code), ["In a closure", "With a language", "Over (two), lines", "On its own line", "In a view"]);
}

/// The plural forms given to `trn` make one catalog key, and forms held in names make none.
#[test]
fn the_plural_scan_reads_the_forms_given_to_trn() {
    let code = r#"
        i18n::trn(lang, count as u64, "{n} glyph", "{n} glyphs");
        trn(lang, n, ONE, OTHER);
        i18n().trn_plain(lang, n, "{n} row", "{n} rows");
    "#;
    assert_eq!(plural_literals_in(code), ["{n} glyph|{n} glyphs"]);
}

/// The report lists the choices of menus whose names come from another crate or from a table.
#[test]
fn untranslated_report_checks_the_choices_of_menus() {
    let names = runtime_choice_names();
    for name in ["No Dither", "Selective", "None (Color Preview)", "Copyrighted"] {
        assert!(names.contains(name), "the report skips {name}");
    }
    let literals = tl_literals();
    for name in ["Hex by Row", "Move All Objects", "Tabular Lining", "Smooth Color"] {
        assert!(literals.contains(name), "the report skips {name}");
    }
}

/// The report lists the Create Font window's own text, the names it looks up at run time, its counted strings and
/// the errors of the font crate.
#[test]
fn untranslated_report_checks_the_create_font_window() {
    let literals = tl_literals();
    for text in ["Unicode variation sequences", "Font preview", "Weight master families", "Cubic endpoint", "Designer website"] {
        assert!(literals.contains(text), "the report skips {text}");
    }
    assert!(plural_literals().contains("{n} character|{n} characters"));
    let names = runtime_choice_names();
    for name in ["Western European", "Bold Italic", "(Bold drawing)"] {
        assert!(names.contains(name), "the report skips {name}");
    }
    let reported = reported_messages();
    for message in [
        "Match the winding of corresponding weight contours.",
        "The outline extends outside its artboard.",
        "Move the vertical origin closer to the outline of this glyph.",
        "The installed font was removed.",
        "UFOZ omits Windows ascent above 65,535 font units.",
        "The artboard for {glyph} has no filled shape. Draw a closed path with a fill on it.",
    ] {
        assert!(reported.contains(message), "the report skips {message}");
    }
    let with_detail: Vec<_> = reported.iter().filter(|m| m.starts_with("Map the variation sequence to an existing named glyph.")).collect();
    assert_eq!(with_detail, ["Map the variation sequence to an existing named glyph."], "the window looks up the first line of an error");
}

/// The first line of a font error is read when it is a sentence, without the glyph on the line after it. Names, tags and
/// comments are left out.
#[test]
fn the_sentence_scan_reads_the_first_line_of_a_font_error() {
    let code = r#"
        format!("Use one mapped character.\n{s}");
        "The font could not be read. Choose another file.";
        format!("Unknown option {}.", key);
        "Regular"; "glyf"; "no capital letter.";
        // "In a comment."
    "#;
    let found = ["Use one mapped character.", "The font could not be read. Choose another file.", "Unknown option {_1}."];
    assert_eq!(sentences_in(code), found);
}

/// The text of each `tl!("…")` and `tl_later!("…")` literal in `code`, escapes resolved ([`string_literal`]). The
/// literal may be on a line of its own, where rustfmt puts one that is too long for the macro's line.
fn tl_literals_in(code: &str) -> Vec<String> {
    let calls = ["tl!(", "tl_later!("].into_iter().flat_map(|marker| code.match_indices(marker));
    calls
        .filter_map(|(at, marker)| {
            let rest = code[at + marker.len()..].trim_start();
            if !rest.starts_with('"') {
                return None;
            }
            let (_, end, text) = literal_at(rest, 0)?;
            let after = rest[end..].trim_start();
            after.strip_prefix(',').unwrap_or(after).trim_start().starts_with(')').then_some(text).flatten()
        })
        .collect()
}

/// A literal is read on the macro's line or on its own, with or without a comma after it. An argument that only starts
/// with a literal is no literal.
#[test]
fn the_tl_scan_reads_a_literal_on_its_own_line() {
    let code = r#"
        tl!("One line");
        let tip = tl!(
            "Wrapped \"quote\""
        );
        tl_later!(
            "Later, with a comma",
        );
        tl!("Names tl!( in its text");
        tl!("Not only " + rest);
        tl!(label);
    "#;
    assert_eq!(tl_literals_in(code), ["One line", "Wrapped \"quote\"", "Names tl!( in its text", "Later, with a comma"]);
}

/// The report lists the tooltips of the Start Arrow switch and of the Point Options rows, which are too long for one line.
#[test]
fn untranslated_report_checks_the_control_bar_switches() {
    let literals = tl_literals();
    let start_arrow = "With the Width tool, shows an arrow beside a selected or hovered closed path whose stroke has a width profile; drag it to move where the profile starts.";
    assert!(literals.contains(start_arrow));
    let missing: Vec<&str> = crate::menus::point_options::OPTIONS.iter().map(|option| option.tip).filter(|tip| !literals.contains(*tip)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// Crates whose undo steps the History panel lists. Crates grouped together call one another's functions, so they are
/// read as one.
const UNDO_CRATES: &[&[&str]] = &[&["engine"], &["tools"], &["ui-egui", "ui-dialogs"]];

/// Calls whose first argument names an undo step.
const UNDO_MARKERS: &[&str] = &[".edit(", "begin_interaction(", "Action::Begin(", "begin_named_undo_group(Some("];

/// The call whose first argument is the template of an undo step's name (`Session::edit_named`).
const NAMED_MARKER: &str = ".edit_named(";

/// A function in a source file, as [`undo_labels`] reads it.
struct SourceFn<'a> {
    file: usize,
    name: &'a str,
    /// Declared `pub` (`pub(crate)`, `pub(super)`), so other files call it too.
    public: bool,
    /// Position of its `label` parameter among a call's arguments (`self` not counted).
    label: Option<usize>,
    /// Position, counted the same way, of a `warning`, `note` or `notice` parameter that takes text, in a function that
    /// answers no question about it (does not return a `bool`).
    warning: Option<usize>,
    /// Takes `self`: called as `.name(`, so a free function of the same name (`background::run`) is not it.
    method: bool,
    /// What stands between its parameters and its body: the return type, and a `where` clause.
    returns: &'a str,
    body: &'a str,
}

/// Every undo step name in [`UNDO_CRATES`] (test modules aside) that the sources write as a
/// literal: the first argument at each of [`UNDO_MARKERS`], the argument a function whose `label`
/// parameter reaches one of them takes at each of its calls, and the value of each `let label = …`
/// in a function that passes `label` on. A literal counts where it is the value (`"Move"`,
/// `if copy { "Copy" } else { "Move" }`, a match arm's result). A call of a function named
/// `…label` (`pf_label(op)`, `kind.label()`) gives the literals that function returns in the same
/// file. A name built with `format!` or taken from data (an effect's, a plug-in's) is not read.
pub fn undo_labels() -> std::collections::BTreeSet<String> {
    undo_scan().labels
}

/// The confirm a run shows before a script turns off the external script warning, which the message
/// scan doesn't read, is translated in each language of [`COMPLETE_MESSAGES`].
#[test]
fn script_warning_off_question_is_translated() {
    let question = vectorcraft_engine::script::dom::preferences::WARNING_OFF_QUESTION;
    for code in COMPLETE_MESSAGES {
        let lang = lang(code);
        assert_ne!(message(lang, question), question, "{code}");
    }
}

/// What [`undo_scan`] finds in [`UNDO_CRATES`].
struct UndoScan {
    /// The step names written as literals ([`undo_labels`]).
    labels: std::collections::BTreeSet<String>,
    /// The templates step names are made from with `Session::edit_named` (its first argument).
    templates: std::collections::BTreeSet<String>,
    /// The format strings of the step names built with `format!` where [`undo_labels`] reads a
    /// name.
    formatted: std::collections::BTreeSet<String>,
}

/// The undo step names and templates in [`UNDO_CRATES`] (see [`undo_labels`]).
fn undo_scan() -> UndoScan {
    let crates = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = std::collections::BTreeSet::new();
    let mut templates = std::collections::BTreeSet::new();
    let mut formatted = std::collections::BTreeSet::new();
    for group in UNDO_CRATES {
        let files: Vec<String> = group.iter().flat_map(|krate| undo_sources(&crates.join(krate).join("src"))).collect();
        let fns: Vec<SourceFn> = files.iter().enumerate().flat_map(|(i, t)| source_fns(i, t)).collect();
        // Functions whose `label` parameter reaches a marker, directly or through one another.
        let mut forwards = vec![false; fns.len()];
        loop {
            let before = forwards.clone();
            for (i, f) in fns.iter().enumerate().filter(|(_, f)| f.label.is_some()) {
                let passed = |g: &SourceFn| call_args(f.body, g).iter().any(|a| bare(a) == "label");
                forwards[i] |= marker_args(f.body).iter().any(|a| bare(a) == "label") || fns.iter().zip(&before).any(|(g, &on)| on && passed(g));
            }
            if forwards == before {
                break;
            }
        }
        let forwarders: Vec<&SourceFn> = fns.iter().zip(&forwards).filter(|(_, on)| **on).map(|(f, _)| f).collect();
        // Each expression that gives a step's name, with the file it is in.
        let mut exprs: Vec<(usize, &str)> = vec![];
        for (i, t) in files.iter().enumerate() {
            exprs.extend(marker_args(t).into_iter().map(|a| (i, a)));
            for g in forwarders.iter().filter(|g| g.public || g.file == i) {
                exprs.extend(call_args(t, g).into_iter().map(|a| (i, a)));
            }
        }
        for f in &fns {
            let mut passed = marker_args(f.body);
            passed.extend(forwarders.iter().flat_map(|g| call_args(f.body, g)));
            if !passed.iter().any(|a| bare(a).starts_with("label")) {
                continue;
            }
            for (at, m) in f.body.match_indices("let label =") {
                let rest = &f.body[at + m.len()..];
                exprs.push((f.file, rest[..top_level(rest).1].trim()));
            }
        }
        for (file, e) in exprs {
            label_literals(e, file, &fns, &mut out, &mut formatted);
        }
        for t in &files {
            let named = t.match_indices(NAMED_MARKER).filter_map(|(at, _)| arguments(&t[at + NAMED_MARKER.len()..]).first().copied());
            templates.extend(named.filter_map(leading_text));
        }
    }
    UndoScan { labels: out, templates, formatted }
}

/// The sources of a crate's `src` directory, test modules and files and comments aside.
fn undo_sources(dir: &std::path::Path) -> Vec<String> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") && !name.starts_with("tests") && !name.ends_with("_tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                out.push(without_comments(&without_test_modules(&text)));
            }
        }
    }
    out
}

/// `text` with each comment removed: a `//` comment, and a `/* … */` comment (nested ones
/// included), which becomes a space. A `//` or `/*` inside a string or character literal stays.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        if let Some(end) = (c == '"' || c == '\'').then(|| quoted_end(text, i)).flatten() {
            out.push_str(&text[i..end]);
            i = end;
        } else if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(text.len(), |n| i + n);
        } else if text[i..].starts_with("/*") {
            i = block_comment_end(text, i);
            out.push(' ');
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Where the `/* … */` comment starting at `text[at]` ends, past the comments nested in it; the
/// end of `text` when the comment is not closed.
fn block_comment_end(text: &str, at: usize) -> usize {
    let (mut depth, mut i) = (0usize, at);
    while let Some(c) = text[i..].chars().next() {
        if text[i..].starts_with("/*") {
            depth += 1;
            i += 2;
        } else if text[i..].starts_with("*/") {
            depth = depth.saturating_sub(1);
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += c.len_utf8();
        }
    }
    text.len()
}

/// Where the string or character literal starting at `text[at]` (a `"` or `'`) ends, raw strings
/// (`r#"…"#`) included; `None` for a lifetime's `'`.
fn quoted_end(text: &str, at: usize) -> Option<usize> {
    let rest = &text[at + 1..];
    if text[at..].starts_with('\'') {
        let mut it = rest.char_indices();
        let (_, c) = it.next()?;
        if c == '\\' {
            it.next()?;
            return it.find(|(_, c)| *c == '\'').map(|(n, _)| at + 1 + n + 1);
        }
        return it.next().filter(|(_, c)| *c == '\'').map(|(n, _)| at + 1 + n + 1);
    }
    if let Some(hashes) = raw_hashes(text, at) {
        let close = format!("\"{}", "#".repeat(hashes));
        return rest.find(&close).map(|n| at + 1 + n + close.len());
    }
    let mut it = rest.char_indices();
    while let Some((n, c)) = it.next() {
        match c {
            '\\' => {
                it.next();
            }
            '"' => return Some(at + 1 + n + 1),
            _ => {}
        }
    }
    None
}

/// The number of `#` around the raw string literal whose opening `"` is at `text[quote]` (`r"…"`,
/// `r#"…"#`, `br#"…"#`); `None` when the literal is not raw.
fn raw_hashes(text: &str, quote: usize) -> Option<usize> {
    let hashes = quote - text[..quote].trim_end_matches('#').len();
    text[..quote - hashes].ends_with('r').then_some(hashes)
}

/// The string literal whose opening `"` is at `text[quote]`: where it starts, its prefix (`r`,
/// `r#`, `b`, `br`, `c`, `cr`) included, where it ends, and its text when it is a `&str` literal:
/// a `"…"` literal with its escapes resolved (see [`string_literal`]), or a raw `r"…"` or `r#"…"#`
/// literal as written, backslashes included (https://doc.rust-lang.org/reference/tokens.html#raw-string-literals).
/// A byte string or a C string has no text; `None` when the literal is not closed.
fn literal_at(text: &str, quote: usize) -> Option<(usize, usize, Option<String>)> {
    let end = quoted_end(text, quote)?;
    let raw = raw_hashes(text, quote);
    let mut start = quote - raw.map_or(0, |hashes| hashes + 1);
    let not_text = text[..start].ends_with(['b', 'c']) && !text[..start - 1].ends_with(|c: char| c.is_alphanumeric() || c == '_');
    if not_text {
        start -= 1;
        return Some((start, end, None));
    }
    let lit = match raw {
        Some(hashes) => Some(text[quote + 1..end - 1 - hashes].to_string()),
        None => string_literal(&text[quote + 1..]),
    };
    Some((start, end, lit))
}

/// The text of the `&str` literal `s` starts with (`"…"`, `r"…"`, `r#"…"#`), as [`literal_at`]
/// reads it; `None` when `s` does not start with one.
fn leading_text(s: &str) -> Option<String> {
    let quote = s.find('"')?;
    let prefix = &s[..quote];
    let raw_prefix = prefix.strip_prefix('r').is_some_and(|hashes| hashes.chars().all(|c| c == '#'));
    if !prefix.is_empty() && !raw_prefix {
        return None;
    }
    literal_at(s, quote)?.2
}

/// In `s` (the text after an opening bracket), the offset of each top-level `,`, and where the
/// list ends: at the bracket that closes it, a top-level `;`, or the end of `s`.
fn top_level(s: &str) -> (Vec<usize>, usize) {
    let (mut commas, mut depth, mut i) = (vec![], 0usize, 0);
    while let Some(c) = s[i..].chars().next() {
        if let Some(end) = (c == '"' || c == '\'').then(|| quoted_end(s, i)).flatten() {
            i = end;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return (commas, i),
            ')' | ']' | '}' => depth -= 1,
            ';' if depth == 0 => return (commas, i),
            ',' if depth == 0 => commas.push(i),
            _ => {}
        }
        i += c.len_utf8();
    }
    (commas, s.len())
}

/// The length of the block at the start of `s` (which starts with `{`), braces included.
fn block_len(s: &str) -> usize {
    let mut at = 1;
    while at < s.len() {
        let end = at + top_level(&s[at..]).1;
        if !s[end..].starts_with(';') {
            return (end + 1).min(s.len());
        }
        at = end + 1;
    }
    s.len()
}

/// The arguments of the call whose `(` comes just before `s`, trimmed.
fn arguments(s: &str) -> Vec<&str> {
    let (commas, end) = top_level(s);
    let mut out = vec![];
    let mut start = 0;
    for at in commas.into_iter().chain([end]) {
        out.push(s[start..at].trim());
        start = at + 1;
    }
    out
}

/// The functions defined in a source file, with their bodies.
fn source_fns(file: usize, text: &str) -> Vec<SourceFn<'_>> {
    let mut out = vec![];
    for (at, _) in text.match_indices("fn ") {
        if text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let after = &text[at + 3..];
        let name_len = after.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(after.len());
        let (name, mut rest) = after.split_at(name_len);
        if rest.starts_with('<') {
            let mut depth = 0;
            let close = rest
                .char_indices()
                .find(|&(n, c)| {
                    depth += match c {
                        '<' => 1,
                        '>' if !rest[..n].ends_with('-') => -1,
                        _ => 0,
                    };
                    depth == 0
                })
                .map(|(n, _)| n);
            rest = close.map_or("", |n| &rest[n + 1..]);
        }
        let Some(params) = rest.strip_prefix('(') else { continue };
        let taken = arguments(params);
        let names: Vec<&str> = taken.iter().map(|p| p.split(':').next().unwrap_or("").trim().trim_start_matches("mut ").trim()).collect();
        let after_params = &params[top_level(params).1..];
        let (Some(open), semi) = (after_params.find('{'), after_params.find(';')) else { continue };
        if semi.is_some_and(|s| s < open) {
            continue;
        }
        let body = &after_params[open..];
        let body = &body[..block_len(body)];
        let skip = usize::from(names.first().is_some_and(|n| n.ends_with("self")));
        let line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..at];
        let label = names.iter().position(|n| *n == "label").map(|k| k - skip);
        let returns = &after_params[..open];
        let is_warning = |(name, param): (&&str, &&str)| {
            let text = ["String", "str"].iter().any(|t| holds_ascii_word(param, t)) && !param.contains("&mut ");
            ["warning", "note", "notice"].contains(name) && text
        };
        let warning = names.iter().zip(&taken).position(is_warning).filter(|_| !holds_ascii_word(returns, "bool")).map(|k| k - skip);
        out.push(SourceFn { file, name, public: line.contains("pub"), label, warning, method: skip == 1, returns, body });
    }
    out
}

/// The first argument at each of [`UNDO_MARKERS`] in `text`.
fn marker_args(text: &str) -> Vec<&str> {
    UNDO_MARKERS.iter().flat_map(|m| text.match_indices(m).filter_map(move |(at, _)| arguments(&text[at + m.len()..]).first().copied())).collect()
}

/// The argument at `g`'s `label` position at each call of `g` in `text`.
fn call_args<'a>(text: &'a str, g: &SourceFn) -> Vec<&'a str> {
    g.label.map(|k| arguments_at(text, g, k)).unwrap_or_default()
}

/// The argument at position `k` of each call of `g` in `text`.
fn arguments_at<'a>(text: &'a str, g: &SourceFn, k: usize) -> Vec<&'a str> {
    let call = format!("{}(", g.name);
    text.match_indices(&call)
        .filter(|(at, _)| !text[..*at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') && !text[..*at].ends_with("fn "))
        .filter(|(at, _)| text[..*at].ends_with('.') == g.method)
        .filter_map(|(at, _)| arguments(&text[at + call.len()..]).get(k).copied())
        .collect()
}

/// An expression without a leading `&` and trailing conversions (`.into()`, `.to_string()`).
fn bare(e: &str) -> &str {
    let mut e = e.trim().trim_start_matches('&');
    while let Some(s) = [".into()", ".to_string()", ".clone()", ".as_str()", ".to_owned()"].iter().find_map(|t| e.strip_suffix(t)) {
        e = s.trim_end();
    }
    e
}

/// Add the step names expression `e` in source file `file` gives (see [`undo_labels`]) to `out`,
/// and the format string of a name it builds with `format!` to `formatted`.
fn label_literals(
    e: &str,
    file: usize,
    fns: &[SourceFn],
    out: &mut std::collections::BTreeSet<String>,
    formatted: &mut std::collections::BTreeSet<String>,
) {
    let mut e = bare(e);
    if let Some(args) = e.strip_prefix("format!(") {
        formatted.extend(leading_text(args.trim_start()));
        return;
    }
    if let Some(body) = e.strip_prefix('|').and_then(|r| r.find('|').map(|n| &r[n + 1..])) {
        e = body.trim();
    }
    let values = string_literals(e, |before, after| {
        let before = before.trim_end();
        let value = before.is_empty() || ["{", "=>", "else", "Some(", "unwrap_or("].iter().any(|t| before.ends_with(t));
        value && !after.trim_start().starts_with("=>") && !after.trim_start().starts_with('|')
    });
    if !values.is_empty() {
        out.extend(values);
        return;
    }
    let Some(inner) = e.strip_suffix(')') else { return };
    let Some(open) = inner.rfind('(').filter(|n| !inner[n + 1..].contains(')')) else { return };
    let name_at = inner[..open].rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |n| n + 1);
    let name = &inner[name_at..open];
    let method = inner[..name_at].ends_with('.');
    if name.ends_with("label") && (name != "label" || method) {
        for f in fns.iter().filter(|f| f.file == file && f.name == name) {
            out.extend(string_literals(f.body, |_, after| !after.trim_start().starts_with("=>") && !after.trim_start().starts_with('|')));
        }
    }
}

/// The text of each `&str` literal in `e` (`"…"`, `r"…"`, `r#"…"#`, see [`literal_at`]) that `keep`
/// accepts, given the text before the literal and its prefix and the text after it. Byte strings and
/// C strings are not read.
fn string_literals(e: &str, keep: impl Fn(&str, &str) -> bool) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(c) = e[i..].chars().next() {
        if c == '"'
            && let Some((start, end, lit)) = literal_at(e, i)
        {
            if let Some(lit) = lit
                && keep(&e[..start], &e[end..])
            {
                out.push(lit);
            }
            i = end;
        } else if let Some(end) = (c == '\'').then(|| quoted_end(e, i)).flatten() {
            i = end;
        } else {
            i += c.len_utf8();
        }
    }
    out
}

/// Where each string literal (its prefix included, see [`literal_at`]) and character literal in
/// `code` starts and ends, in order.
fn literal_spans(code: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(c) = code[i..].chars().next() {
        let span = match c {
            '"' => literal_at(code, i).map(|(start, end, _)| (start, end)),
            '\'' => quoted_end(code, i).map(|end| (i, end)),
            _ => None,
        };
        match span {
            Some((start, end)) => {
                out.push((start, end));
                i = end;
            }
            None => i += c.len_utf8(),
        }
    }
    out
}

/// For translators, `cargo test -p vectorcraft-ui-egui dump_source_strings -- --ignored` writes every
/// English interface string to `VECTORCRAFT_I18N_DUMP=<file>`, with the forms given to [`trn`] as their `@plural` row
/// `one|other`, and every status and error message as a
/// catalog template that [`untranslated_report`] checks to `VECTORCRAFT_I18N_DUMP_MESSAGES=<file>`,
/// one per line.
#[test]
#[ignore = "translator tool: writes the files VECTORCRAFT_I18N_DUMP and VECTORCRAFT_I18N_DUMP_MESSAGES name"]
fn dump_source_strings() {
    // test-lint: allow env-gate-unset a translator starts this by hand and names the file to write
    if let Ok(path) = std::env::var("VECTORCRAFT_I18N_DUMP") {
        let mut all = crate::menus::menu_strings();
        all.extend(tl_literals());
        all.extend(undo_labels());
        all.extend(undo_scan().templates);
        all.extend(crate::panels::history::SUBJECT_TEMPLATES.map(String::from));
        let (one, other) = crate::panels::history::SUBJECT_PLURAL;
        all.extend([one.to_string(), other.to_string()]);
        all.extend(plural_literals());
        all.extend(runtime_choice_names());
        all.extend(TEXT_ITEM_LOSSES.map(String::from));
        all.extend(message_part_rows().into_iter().map(|(_, text)| text.to_string()));
        all.extend(unread_kind_names().map(String::from));
        let text: String = all.iter().map(|s| format!("{}\n", s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t"))).collect();
        assert_eq!(text.lines().count(), all.len(), "the dump holds each string on one line");
        let names = runtime_choice_names();
        let missing: Vec<&String> = names.iter().filter(|n| !text.lines().any(|l| l == n.as_str())).collect();
        assert!(missing.is_empty(), "the dump lacks run-time choice names: {missing:?}");
        std::fs::write(path, text).expect("write dump");
    }
    // test-lint: allow env-gate-unset a translator starts this by hand and names the file to write
    if let Ok(path) = std::env::var("VECTORCRAFT_I18N_DUMP_MESSAGES") {
        let text: String = reported_messages().iter().map(|m| format!("{m}\n")).collect();
        std::fs::write(path, text).expect("write dump");
    }
}

/// Names the menus and captions look up at run time: document units, DXF drawing units, grid sizes,
/// grid color choices, built-in flattener presets, the character sets, font styles and drawings of Create Font, and
/// the choices of the menus whose types are outside the interface.
fn runtime_choice_names() -> std::collections::BTreeSet<String> {
    use vectorcraft_doc::{CopyrightStatus, ImageMap};
    use vectorcraft_engine::cmd::FlattenOptions;
    use vectorcraft_engine::cmd::flatten::{Highlight, Overprints};
    use vectorcraft_engine::font_collection::{STYLES, face_detail};
    use vectorcraft_render::encode::quantize::{Dither, Reduction};

    vectorcraft_doc::Unit::ALL
        .iter()
        .map(|u| u.label())
        .chain(vectorcraft_cad::import::UNITS_NAMES)
        .chain(vectorcraft_doc::GridSize::ALL.iter().map(|g| g.label()))
        .chain(vectorcraft_doc::setup::GRID_COLOR_PRESETS.iter().map(|(name, _)| *name))
        .chain(["Custom"])
        .chain(FlattenOptions::PRESETS.into_iter().filter_map(FlattenOptions::preset_label))
        .chain(vectorcraft_engine::font_export::CHARACTER_SETS.iter().map(|&(name, _)| name))
        .chain(STYLES.iter().map(|style| style.label()))
        .chain(Dither::ALL.iter().map(|d| d.label()))
        .chain(Reduction::ALL.iter().map(|r| r.label()))
        .chain(Highlight::ALL.iter().map(|h| h.label()))
        .chain(Overprints::ALL.iter().map(|o| o.label()))
        .chain(ImageMap::ALL.iter().map(|m| m.label()))
        .chain(CopyrightStatus::ALL.iter().map(|c| c.label()))
        .chain(vectorcraft_brush::Variation::offered(true).iter().map(|v| v.label()))
        .chain(vectorcraft_color::palette_io::PaletteFormat::ALL.iter().map(|f| f.label()))
        .chain(vectorcraft_color::recolor::Method::ALL.iter().map(|m| m.label()))
        .chain(vectorcraft_render::AntiAlias::ALL.iter().map(|a| a.label()))
        .map(String::from)
        .chain(STYLES.into_iter().map(face_detail))
        .collect()
}

/// Languages whose catalogs leave [`MENU_KEEP_AS_IS`] in English.
const KEEPS_MENU_NAMES: [&str; 20] =
    ["cs", "de", "el", "es", "fr", "hi", "hu", "it", "ja", "ka", "ko", "pl", "pt-br", "ru", "sv", "uk", "vi", "fi", "tr", "ca"];

/// Menu labels the menu-complete catalogs (Czech, German, Spanish, Italian, Japanese, Brazilian Portuguese) show as they are: the product name, a format name, the built-in workspace
/// names and the perspective grid presets (names, shown untranslated wherever else they appear).
/// Each language's own name in the Language menu is left alone too.
const MENU_KEEP_AS_IS: &[&str] = &[
    "VectorCraft",
    "OpenType",
    "Essentials",
    "Essentials Classic",
    "Automation",
    "Layout",
    "Painting",
    "Printing and Proofing",
    "Tracing",
    "Touch",
    "Typography",
    "Web",
    "[1P-Normal View]",
    "[1P-Low View]",
    "[1P-High View]",
    "[2P-Normal View]",
    "[2P-Low View]",
    "[2P-High View]",
    "[3P-Normal View]",
    "[3P-Low View]",
];

/// Every menu title, submenu, item and header label with its command and params (`""`/null for
/// the ones that run nothing).
fn menu_labels() -> Vec<(String, String, serde_json::Value)> {
    use crate::menus::Node;
    fn walk(items: &[Node], out: &mut Vec<(String, String, serde_json::Value)>) {
        for i in items {
            match i {
                Node::Item(it) if crate::menus::unbound(&it.command.id) => out.push((it.label.clone(), String::new(), serde_json::Value::Null)),
                Node::Item(it) => out.push((it.label.clone(), it.command.id.clone(), it.command.params.clone())),
                Node::Heading(l) => out.push((l.clone(), String::new(), serde_json::Value::Null)),
                Node::Submenu { label, children, .. } => {
                    out.push((label.clone(), String::new(), serde_json::Value::Null));
                    walk(children, out);
                }
                _ => {}
            }
        }
    }
    let mut labels = vec![];
    for (title, items) in crate::menus::menu_tree() {
        labels.push((title.to_string(), String::new(), serde_json::Value::Null));
        walk(&items, &mut labels);
    }
    labels
}

/// The effect an Effect menu item (`effect.apply` or `effect.dialog`) runs.
fn menu_item_effect<'a>(id: &str, p: &'a serde_json::Value) -> Option<&'a str> {
    p.get("effect").and_then(serde_json::Value::as_str).filter(|_| matches!(id, "effect.apply" | "effect.dialog"))
}

/// The label a menu item shows in `lang`, as the menus resolve it: a built-in Effect menu item by
/// its effect's name ([`crate::menus::effect_item_label`]), any other command by its id's row or
/// its English label, and a submenu, an unbuilt item or a placeholder by its English label.
fn shown_menu_label(lang: Lang, item: &crate::menus::Node) -> Option<String> {
    use crate::menus::Node;
    match item {
        Node::Item(it) if crate::menus::unbound(&it.command.id) => Some(tr(lang, &it.label).to_string()),
        Node::Item(it) => {
            let (id, p) = (it.command.id.as_str(), &it.command.params);
            Some(crate::menus::effect_item_label(id, p, lang).unwrap_or_else(|| tr_id(lang, id, &it.label).to_string()))
        }
        Node::Submenu { label, .. } => Some(tr(lang, label).to_string()),
        _ => None,
    }
}

/// Items side by side in a menu show different labels in every language, so each can be told
/// from the others. Items with the same English label (the slots of a recent-files list) are
/// alike in every language.
#[test]
fn menu_items_side_by_side_have_different_labels() {
    use crate::menus::Node;
    fn walk(lang: Lang, path: &str, items: &[Node], out: &mut Vec<String>) {
        let mut seen: std::collections::BTreeMap<String, (&str, &str)> = std::collections::BTreeMap::new();
        for item in items {
            let Some(shown) = shown_menu_label(lang, item) else { continue };
            let (english, what) = match item {
                Node::Item(it) if crate::menus::unbound(&it.command.id) => (it.label.as_str(), "submenu, unbuilt item or placeholder"),
                Node::Item(it) => (it.label.as_str(), menu_item_effect(&it.command.id, &it.command.params).unwrap_or(it.command.id.as_str())),
                Node::Submenu { label, .. } => (label.as_str(), "submenu or unbuilt item"),
                _ => continue,
            };
            match seen.get(&shown) {
                Some(&(other, other_what)) if other != english => {
                    out.push(format!("{}: {path}: {other:?} ({other_what}) and {english:?} ({what}) both show {shown:?}", lang.code()));
                }
                Some(_) => {}
                None => {
                    seen.insert(shown, (english, what));
                }
            }
            if let Node::Submenu { label, children, .. } = item {
                walk(lang, &format!("{path} › {label}"), children, out);
            }
        }
    }
    let tree = crate::menus::menu_tree();
    let mut same = vec![];
    for lang in Lang::all() {
        for (title, items) in &tree {
            walk(lang, title, items, &mut same);
        }
    }
    assert!(same.is_empty(), "{} pairs of menu items look alike:\n{}", same.len(), same.join("\n"));
}

/// Whether a menu label shows an id: a dotted command id, inside backticks or outside them, or
/// `key`, the command or effect id of its item, on its own.
fn label_shows_an_id(label: &str, key: &str) -> bool {
    let plain = label.replace('`', " ");
    !command_ids(&plain).is_empty() || plain.trim() == key
}

#[test]
fn label_shows_an_id_finds_ids_in_backticks_and_bare_keys() {
    let key = "type.convertListToText";
    assert!(label_shows_an_id("type.convertListToText", key));
    assert!(label_shows_an_id("`type.convertListToText`", key));
    assert!(label_shows_an_id("`type.convertListToText", key));
    assert!(label_shows_an_id("Convert (`slice.list`)", key));
    assert!(label_shows_an_id("roughen", "roughen"));
    assert!(label_shows_an_id("`roughen`", "roughen"));
    assert!(!label_shows_an_id("Convert to Text", key));
    assert!(!label_shows_an_id("Roughen…", "roughen"));
}

/// Menu items show words, never the command or effect id their catalog row is keyed by.
#[test]
fn menu_items_never_show_an_id() {
    fn walk(lang: Lang, items: &[crate::menus::Node], out: &mut Vec<String>) {
        for item in items {
            match item {
                crate::menus::Node::Item(it) if !crate::menus::unbound(&it.command.id) => {
                    let (l, id) = (&it.label, it.command.id.as_str());
                    let key = menu_item_effect(id, &it.command.params).unwrap_or(id);
                    let shown = shown_menu_label(lang, item).unwrap_or_default();
                    if label_shows_an_id(&shown, key) && !label_shows_an_id(l, key) {
                        out.push(format!("{}: {l:?} ({key}) shows {shown:?}", lang.code()));
                    }
                }
                crate::menus::Node::Submenu { children, .. } => walk(lang, children, out),
                _ => {}
            }
        }
    }
    let tree = crate::menus::menu_tree();
    let mut ids = vec![];
    for lang in Lang::all() {
        for (_, items) in &tree {
            walk(lang, items, &mut ids);
        }
    }
    assert!(ids.is_empty(), "{} menu items show an id:\n{}", ids.len(), ids.join("\n"));
}

/// The labels toggling items switch to ("Show Guides" once guides are hidden…), from a document
/// with every toggle flipped.
fn toggled_labels() -> Vec<String> {
    use serde_json::json;
    let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("object.envelope.makeWithWarp", json!({})).unwrap();
    let toggles = [
        "view.outline",
        "view.edges",
        "view.cornerWidget",
        "view.shapeWidgets",
        "view.textThreads",
        "type.hiddenCharacters",
        "view.gradientAnnotator",
        "view.livePaintGaps",
        "view.curvatureComb",
        "view.fontMetricGuides",
        "view.objectCenters",
        "view.artboards",
        "view.template",
        "view.rulers",
        "view.videoRulers",
        "view.boundingBox",
        "view.transparencyGrid",
        "view.guides",
        "view.grid",
        "view.guides.lock",
        "view.slices.hide",
        "view.printTiling",
        "perspective.grid.show",
        "perspective.grid.rulers",
        "perspective.grid.lock",
        "object.envelope.editContents",
    ];
    let mut labels = vec![];
    for id in toggles {
        let before = crate::menus::dynamic_label(&app, id, "");
        app.run(id, json!({})).unwrap();
        let after = crate::menus::dynamic_label(&app, id, "");
        assert_ne!(before, after, "{id} didn't toggle its label");
        labels.extend([before, after]);
    }
    labels
}

/// Whether `catalog` has a `@msg` or `@msgplural` row for the message template `m` in `lang`.
fn has_message_row(catalog: &I18n, lang: Lang, m: &str) -> bool {
    ["@msg", "@msgplural"].iter().any(|context| catalog.get(lang, context, m).is_some())
}

/// Prints, per language, the strings its catalog has no row for: menu strings (titles, submenus,
/// items, headers, command labels and menu paths), `tl!` and `tl_later!` literals and those given to `tr` (all under
/// "tl! strings"), the plural forms given to `trn`, undo step names and their templates, the menu labels with the Show/Hide pairs and the context menu, render-site labels,
/// status and error messages, text item loss names, the parts of messages that have rows of their own
/// ([`message_part_rows`]), PostScript error meanings, default swatch names,
/// PDF page box names (their `page-box` rows), run-time choice names and the words of the Missing Profile and Embedded Profile Mismatch questions. The interface
/// shows a missing string in English, so a gap never fails this test; its assertions catch a scan
/// that stopped finding strings. `cargo xtask ci` and `cargo xtask i18n-report` run it with
/// `--nocapture`.
#[test]
fn untranslated_report() {
    use std::collections::{BTreeMap, BTreeSet};
    // For each kind of string, the languages checked and what each one lacks.
    let mut gaps: Vec<(&str, BTreeMap<&str, BTreeSet<String>>)> = Vec::new();
    let mut add = |code: &'static str, what: &'static str, missing: BTreeSet<String>| {
        let at = gaps.iter().position(|(w, _)| *w == what).unwrap_or_else(|| {
            gaps.push((what, BTreeMap::new()));
            gaps.len() - 1
        });
        gaps[at].1.insert(code, missing);
    };

    let catalog = shared();
    let strings = crate::menus::menu_strings();
    assert!(strings.len() > 500, "menu scan found only {} strings", strings.len());
    let literals = tl_literals();
    assert!(literals.len() > 300, "scan found only {} tl! and tl_later! literals", literals.len());
    // Undo step names: the recorded names and the Liquify tools' step names (`{} Tool`). A name's
    // row is its plain row or the row of the same name with an ellipsis
    // (`panels::history::step_name`); a template made with `Session::edit_named` needs a plain
    // row, which `panels::history::entry_name` fills. A step that applies an effect is named as
    // the Effect menu names it (`i18n::has_effect_name`), listed under "effect names".
    let scan = undo_scan();
    let mut undo = scan.labels;
    assert!(undo.len() > 300, "scan found only {} undo labels", undo.len());
    let effect_ids: Vec<&'static str> = vectorcraft_effects::effect_catalog().iter().map(|e| e.id).collect();
    let liquify = ["warp", "twirl", "pucker", "bloat", "scallop", "crystallize", "wrinkle"];
    undo.extend(liquify.iter().filter_map(|k| vectorcraft_tools::distort::liquify::LiquifyKind::parse(k)).map(|k| format!("{} Tool", k.label())));
    assert_eq!(scan.formatted.iter().collect::<Vec<_>>(), ["{} Tool"], "step names built with format! (make them with Session::edit_named)");
    assert!(scan.templates.len() >= 3, "scan found only the templates {:?}", scan.templates);
    let messages = reported_messages();
    assert!(messages.len() > 300, "scan found only {} messages", messages.len());
    let (swatches, groups) = vectorcraft_color::default_swatches(vectorcraft_color::cms::Model::Rgb);
    // The greys' `K=` values read the same in any language.
    let swatch_names: BTreeSet<String> = swatches
        .iter()
        .map(|s| s.name.clone())
        .chain(groups.iter().flat_map(|g| std::iter::once(g.name.clone()).chain(g.swatches.iter().map(|s| s.name.clone()))))
        .chain([vectorcraft_color::swatch::REGISTRATION.to_string()])
        .filter(|n| !n.starts_with("K="))
        .collect();
    let choice_names = runtime_choice_names();
    let plurals = plural_literals();

    for lang in Lang::all().filter(|l| l.complete_menus()) {
        let code = lang.code();
        // Languages that keep the product, workspace and perspective preset names in English.
        let kept = |s: &str| KEEPS_MENU_NAMES.contains(&code) && MENU_KEEP_AS_IS.contains(&s);
        add(code, "menu strings", strings.iter().filter(|s| !kept(s) && !has(lang, s)).cloned().collect::<BTreeSet<_>>());
        add(code, "tl! strings", literals.iter().filter(|s| !has(lang, s)).cloned().collect::<BTreeSet<_>>());
        add(code, "undo labels", undo.iter().filter(|s| crate::panels::history::step_name(lang, s).is_none()).cloned().collect::<BTreeSet<_>>());
        add(
            code,
            "effect names",
            effect_ids.iter().filter(|id| !crate::i18n::has_effect_name(lang, id)).map(|id| id.to_string()).collect::<BTreeSet<_>>(),
        );
        add(code, "undo label templates", scan.templates.iter().filter(|t| !has(lang, t)).cloned().collect::<BTreeSet<_>>());
        // History's step names that name the objects a step acted on (`panels::history::entry_name`).
        let (one, other) = crate::panels::history::SUBJECT_PLURAL;
        let plural = format!("{one}|{other}");
        let subjects = crate::panels::history::SUBJECT_TEMPLATES.into_iter().filter(|t| !has(lang, t)).map(String::from);
        let subjects = subjects.chain(catalog.get(lang, "@plural", &plural).is_none().then(|| format!("@plural: {plural}")));
        add(code, "undo step subject templates", subjects.collect::<BTreeSet<_>>());
        let render_site =
            RENDER_SITE_ROWS.iter().filter(|(ctx, src)| catalog.get(lang, ctx, src).is_none()).map(|(ctx, src)| format!("{ctx}: {src}"));
        add(code, "render-site labels", render_site.collect());
        add(code, "page box names", page_box_gaps(&catalog, lang));
        add(code, "swatch names", swatch_names.iter().filter(|n| catalog.get(lang, "swatch", n).is_none()).cloned().collect::<BTreeSet<_>>());
        add(code, "profile question words", framework_word_gaps(&catalog, lang));
        add(code, "run-time choice names", choice_names.iter().filter(|n| !has(lang, n)).cloned().collect());
        add(code, "counted strings", plurals.iter().filter(|key| catalog.get(lang, "@plural", key).is_none()).cloned().collect());
    }

    // The menu labels as the menus show them, with what menu strings don't hold: the labels
    // toggling items switch to, the canvas context menu, the macOS menu bar's own labels and its
    // Settings submenu's Preferences pages.
    let labels = menu_labels();
    let language_name = |l: &str| Lang::all().any(|lang| lang.name() == l);
    // Font names and sizes, and installed plug-ins' own names, are not interface text.
    let interface = |(label, id, p): &(String, String, serde_json::Value)| {
        id != "text.setStyle"
            && !crate::menus::lists_plugin(id, p)
            && strings.contains(label.as_str())
            && !MENU_KEEP_AS_IS.contains(&label.as_str())
            && !language_name(label)
    };
    let mut shown: BTreeSet<String> = labels.iter().filter(|l| interface(l)).map(|(l, ..)| l.clone()).collect();
    shown.extend(toggled_labels());
    shown.extend(crate::menus::CONTEXT_LABELS.iter().map(|l| l.to_string()));
    shown.extend(crate::menus::MAC_LABELS.iter().map(|l| l.to_string()));
    shown.extend(vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES.iter().map(|l| l.to_string()));
    for code in KEEPS_MENU_NAMES {
        let lang = lang(code);
        // Labels the menu strings above already listed aren't listed twice.
        let missing = shown.iter().filter(|l| !has(lang, l) && (!lang.complete_menus() || !strings.contains(*l)));
        add(code, "menu labels", missing.cloned().collect::<BTreeSet<_>>());
    }

    // Message templates match by shape as well as by their exact catalog key.
    let shapes = warnings::message_shapes();
    for code in COMPLETE_MESSAGES {
        let lang = lang(code);
        let has_row =
            |m: &String| has_message_row(&catalog, lang, m) || shapes.get(*code).is_some_and(|shapes| shapes.contains(&warnings::message_shape(m)));
        add(code, "messages", messages.iter().filter(|m| !has_row(m)).cloned().collect::<BTreeSet<_>>());
        add(code, "text item loss names", text_item_loss_gaps(&catalog, lang));
        add(code, "message parts", message_part_gaps(&catalog, lang));
        add(code, "unread art kinds", unread_kind_gaps(&catalog, lang));
        let meanings = vectorcraft_eps::POSTSCRIPT_ERRORS.iter().filter(|(_, m)| message(lang, m) == *m).map(|(_, m)| m.to_string());
        add(code, "PostScript error meanings", meanings.collect());
    }

    // A string that every language checked lacks is listed once, under "every language".
    let mut by_language: BTreeMap<&str, Vec<(&str, Vec<&String>)>> = BTreeMap::new();
    let mut everywhere = vec![];
    for (what, langs) in &gaps {
        let first = langs.values().next();
        let common: BTreeSet<&String> = first.into_iter().flatten().filter(|m| langs.values().all(|set| set.contains(*m))).collect();
        if !common.is_empty() {
            everywhere.push((*what, langs.len(), common.iter().copied().collect::<Vec<_>>()));
        }
        for (code, missing) in langs {
            let rest: Vec<&String> = missing.iter().filter(|m| !common.contains(m)).collect();
            if !rest.is_empty() {
                by_language.entry(code).or_default().push((*what, rest));
            }
        }
    }
    let total: usize = gaps.iter().flat_map(|(_, langs)| langs.values()).map(BTreeSet::len).sum();
    let mut out = format!("Untranslated strings, shown in English until a catalog row is added: {total} missing rows\n");
    let list = |out: &mut String, what: &str, missing: &[&String]| {
        *out += &format!("  {what} ({}):\n", missing.len());
        for m in missing {
            *out += &format!("    {}\n", m.replace('\n', "\\n"));
        }
    };
    if !everywhere.is_empty() {
        out += "\nevery language:\n";
        for (what, langs, missing) in &everywhere {
            list(&mut out, &format!("{what}, all {langs} languages checked"), missing);
        }
    }
    for (code, kinds) in &by_language {
        out += &format!("\n{code}:\n");
        for (what, missing) in kinds {
            list(&mut out, what, missing);
        }
    }
    println!("{out}");
}

/// The status and error messages [`untranslated_report`] checks: the message literals of
/// [`MESSAGE_CRATES`], the phrases a parameter schema's error builds at run time
/// ([`SCHEMA_PHRASES`]), path operation errors ([`path_op_messages`]), the warnings about what reading a file
/// changed ([`vectorcraft_doc::read_notes::templates`]), the compensation warning that arrives in command
/// replies, the templates for a paste that dropped features, the warnings for settings a text item does not
/// keep, the warnings that files and commands report ([`warnings::warning_literals`]), the messages of the
/// desktop and browser apps ([`warnings::app_messages`]), and the font messages ([`font_sentences`]). The
/// Create Font window looks up
/// the first line of a font error by itself, so the error stands here without the detail on its second line.
fn reported_messages() -> std::collections::BTreeSet<String> {
    let mut messages = message_literals();
    let fonts = font_sentences();
    messages.retain(|m| m.split_once('\n').is_none_or(|(first, _)| !fonts.contains(first)));
    messages.extend(fonts.difference(&tl_literals()).cloned());
    messages.insert(vectorcraft_engine::font_export::empty_glyph("{glyph}"));
    messages.insert(vectorcraft_engine::font_export::mixed_import_warning());
    messages.extend(SCHEMA_PHRASES.iter().map(|p| p.to_string()));
    messages.extend(path_op_messages());
    messages.extend(vectorcraft_doc::read_notes::templates());
    messages.insert(vectorcraft_engine::cmd::colormgmt::CMYK_BPC_WARNING.to_string());
    messages.insert(crate::sysclip::PASTED_WITH_LOSSES.join("|"));
    messages.insert(crate::sysclip::UNKNOWN_FEATURE.to_string());
    messages.extend(TEXT_ITEM_LOSS_WARNINGS.map(String::from));
    messages.extend(warnings::warning_literals());
    messages.extend(warnings::app_messages());
    messages
}

/// The sentences in the sources of the font crate, the engine's font commands and the Create Font window: the errors,
/// warnings and outline findings that the window shows.
fn font_sentences() -> std::collections::BTreeSet<String> {
    let crates = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("..");
    let of_fonts = |path: &std::path::Path, parent: &std::path::Path, start: &str| {
        path.strip_prefix(parent).is_ok_and(|rest| rest.to_str().is_some_and(|rest| rest.starts_with(start)))
    };
    let (font, engine, window) = (crates.join("font/src"), crates.join("engine/src"), crates.join("ui-egui/src"));
    let files = rust_sources(vec![font.clone(), engine.clone(), window.clone()]);
    let files =
        files.iter().filter(|(path, _)| path.starts_with(&font) || of_fonts(path, &engine, "font_") || of_fonts(path, &window, "font_studio"));
    files.flat_map(|(_, code)| sentences_in(code)).collect()
}

/// The first line of each string literal in `code` that is a sentence, with a capital letter first and a period last, as
/// a catalog template. Comments are not read.
fn sentences_in(code: &str) -> Vec<String> {
    let literals = string_literals(&without_comments(code), |_, _| true);
    let lines = literals.iter().filter_map(|text| text.lines().next());
    lines.filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()) && line.contains(' ') && line.ends_with('.')).map(as_template).collect()
}

/// The messages of `craft_pathops::PathOpsError`, which comes from craft-libs, so no crate in this
/// workspace holds its literals. The match lists every variant, so a new one does not compile
/// until it is added here.
fn path_op_messages() -> Vec<String> {
    use craft_pathops::PathOpsError as E;
    let all = [E::NonFinite, E::OpenPath, E::Degenerate, E::TooComplex];
    all.iter()
        .map(|e| match e {
            E::NonFinite | E::OpenPath | E::Degenerate | E::TooComplex => e.to_string(),
        })
        .collect()
}

/// The English text of the words of the Missing Profile and Embedded Profile Mismatch questions that
/// the catalog of `lang` does not translate. The dialog takes its words from the app's catalogs by
/// their id or their English text, and so does this lookup.
fn framework_word_gaps(catalog: &std::sync::Arc<I18n>, lang: Lang) -> std::collections::BTreeSet<String> {
    use craft::i18n::WordSet as _;
    let words = craft::i18n::Words::from_i18n(std::sync::Arc::clone(catalog), lang);
    let untranslated = |w: &&craft::i18n::Word| matches!(words.get(**w), std::borrow::Cow::Borrowed(_));
    craft::color_ui::ui::ProfileWords::WORDS.iter().filter(untranslated).map(|w| w.english.to_string()).collect()
}

/// The untranslated report lists the profile questions' words, and leaves out a word whose row the
/// catalog has.
#[test]
fn untranslated_report_checks_the_profile_question_words() {
    let catalog = shared();
    let english = framework_word_gaps(&catalog, Lang::EN);
    for word in ["Leave as is (don't color manage)", "The document \u{201c}{name}\u{201d} does not have an embedded {mode} profile."] {
        assert!(english.contains(word), "the report skips {word:?}");
    }
    let cs = lang("cs");
    assert_ne!(tr(cs, "Missing Profile"), "Missing Profile", "the catalog has the title's row");
    assert!(!framework_word_gaps(&catalog, cs).contains("Missing Profile"), "a translated word is not listed");
    let gaps = framework_word_gaps(&catalog, cs);
    for word in [
        "The document \u{201c}{name}\u{201d} has an embedded color profile that does not match the current {mode} working space.",
        "The document \u{201c}{name}\u{201d} does not have an embedded {mode} profile.",
        "Working: {working}",
        "Use the embedded profile ({profile})",
        "Convert to the working space ({profile})",
        "Discard the embedded profile (don't color manage)",
        "Leave as is (don't color manage)",
        "Assign working space",
        "Assign profile:",
    ] {
        assert!(!gaps.contains(word), "Czech opening profile prompt leaves {word:?} untranslated");
    }
}

/// The untranslated report lists the titles of the windows of a file being opened and a drawing
/// being converted.
#[test]
fn untranslated_report_checks_the_names_of_background_jobs() {
    let reported = reported_messages();
    for title in ["Opening {name}", "Converting {name}"] {
        assert!(reported.contains(title), "the report skips {title:?}");
    }
}

/// The page box names whose context has no row in `lang`.
fn page_box_gaps(catalog: &I18n, lang: Lang) -> std::collections::BTreeSet<String> {
    use vectorcraft_pdf::{Choice as _, CropTo};
    CropTo::LABELS.iter().filter(|name| catalog.get(lang, PAGE_BOX_CONTEXT, name).is_none()).map(|name| name.to_string()).collect()
}

/// A page box is named by its `page-box` row. The plain row of the same English word has another meaning, so a box
/// without a row of its own keeps its English name, and the report lists it.
#[test]
fn page_boxes_are_named_by_their_own_rows() {
    use vectorcraft_pdf::{Choice as _, CropTo};
    let rows = "page-box\tTrim\tEndformat-Rahmen\n\tTrim\tÜberlappungsbereich entfernen\n\tCrop\tSchnittmengenfläche";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    assert_eq!(page_box_name_in(&catalog, de, CropTo::Trim), "Endformat-Rahmen");
    assert_eq!(page_box_name_in(&catalog, de, CropTo::Crop), "Crop");
    let gaps = page_box_gaps(&catalog, de);
    assert!(!gaps.contains("Trim"), "a translated box is not listed");
    assert!(gaps.contains("Crop"), "a box translated in another context only is listed");
    assert_eq!(gaps.len() + 1, CropTo::LABELS.len(), "every other box is listed: {gaps:?}");
}

/// Every language but English names each page box, so a Crop To menu does not mix two languages.
#[test]
fn every_complete_catalog_names_the_page_boxes() {
    use vectorcraft_pdf::{Choice as _, CropTo};
    // `cargo xtask catalog-rows` reads the names from this list.
    let boxes = ["Bounding Box", "Art", "Crop", "Trim", "Bleed", "Media"];
    assert_eq!(boxes.as_slice(), CropTo::LABELS);
    let missing: Vec<String> = translated()
        .into_iter()
        .flat_map(|lang| page_box_gaps(i18n(), lang).into_iter().map(move |name| format!("{}: {name}", lang.code())))
        .collect();
    assert!(missing.is_empty(), "{} page box rows missing:\n{}", missing.len(), missing.join("\n"));
}

/// The text item setting names whose context has no row in `lang`.
fn text_item_loss_gaps(catalog: &I18n, lang: Lang) -> std::collections::BTreeSet<String> {
    TEXT_ITEM_LOSSES.into_iter().filter(|name| catalog.get(lang, TEXT_ITEM_LOSS_CONTEXT, name).is_none()).map(String::from).collect()
}

/// The names that [`unread_kinds`] translates.
fn unread_kind_names() -> impl Iterator<Item = &'static str> {
    UNREAD_KINDS.into_iter().chain([UNKNOWN_OPERATORS, UNKNOWN_PART])
}

/// The names of [`unread_kind_names`] whose context has no row in `lang`.
fn unread_kind_gaps(catalog: &I18n, lang: Lang) -> std::collections::BTreeSet<String> {
    unread_kind_names().filter(|name| catalog.get(lang, UNREAD_KIND_CONTEXT, name).is_none()).map(String::from).collect()
}

/// The kinds of unread art without a contextual row appear in the report.
#[test]
fn untranslated_report_checks_unread_art_kinds() {
    let rows = "unread-kind\tplaced files\tPlatzierte Dateien\n\tsymbols\tSymbole";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let gaps = unread_kind_gaps(&catalog, catalog.from_code("de").unwrap());
    assert!(!gaps.contains("placed files"), "a translated kind is not listed");
    assert!(gaps.contains("symbols"), "a kind translated in another context only is listed");
    assert!(gaps.contains(UNKNOWN_OPERATORS), "the entry for operators is listed");
    assert!(gaps.contains(UNKNOWN_PART), "the entry for a part of the file is listed");
    assert_eq!(gaps.len(), UNREAD_KINDS.len() + 1, "every other name is listed: {gaps:?}");
}

/// Every kind of art that the `.ai` reader records as unread has an entry in [`UNREAD_KINDS`], so the interface
/// translates it: the literals and constants at each place that records one.
#[test]
fn every_recorded_unread_kind_is_registered() {
    let crates = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("..");
    let records = ["unreadable(", "unread_object(", "unread_box(", "unsupported.insert(", "hidden_unread.insert(", "mark_unread("];
    let files = rust_sources(vec![crates.join("eps-read/src/import")]);
    let mut consts: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for (name, value) in files.iter().flat_map(|(_, code)| str_consts(code)) {
        consts.entry(name).or_default().push(value);
    }
    let recorded: std::collections::BTreeSet<String> =
        files.iter().flat_map(|(_, code)| marked_source_messages(code, &records, &[], &consts)).collect();
    assert!(recorded.contains("placed files") && recorded.contains("very large images"), "the scan reads literals and constants: {recorded:?}");
    let unregistered: Vec<_> = recorded.iter().filter(|kind| !UNREAD_KINDS.contains(&kind.as_str())).collect();
    assert!(unregistered.is_empty(), "add these kinds to UNREAD_KINDS: {unregistered:?}");
}

/// The text item warnings and the setting names without a contextual row appear in the report.
#[test]
fn untranslated_report_checks_text_item_losses() {
    let reported = reported_messages();
    let saved = "the text item does not keep the {lost} of its object, groups and layers";
    assert!(reported.contains(saved), "the report skips {saved:?}");
    let added = "The text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings.";
    assert!(reported.contains(added), "the report skips {added:?}");
    let reported_warnings = TEXT_ITEM_LOSS_WARNINGS.iter().filter(|warning| reported.contains(**warning)).count();
    assert_eq!(reported_warnings, TEXT_ITEM_LOSS_WARNINGS.len(), "the report skips a warning");
    let rows = "text-item-loss\teffects\tEffekte\n\tfills\tFüllungen";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    let gaps = text_item_loss_gaps(&catalog, de);
    assert!(!gaps.contains("effects"), "a translated setting is not listed");
    assert!(gaps.contains("fills"), "a setting translated in another context only is listed");
    assert_eq!(gaps.len() + 1, TEXT_ITEM_LOSSES.len(), "every other setting is listed: {gaps:?}");
}

/// The rows, by context and English text, that translate a part of a message by itself: the kinds of
/// the warning about an SVG's variables, the tools and the object kinds of Liquify's warning, the parts
/// of a Word document, the entries of a list of font styles, and the patterns that join the entries of
/// a list ([`left_out_kinds`], [`liquify_skip_values`], [`known_list`], [`closest_styles`], [`localized_list`]).
fn message_part_rows() -> Vec<(&'static str, &'static str)> {
    let kinds = LEFT_OUT_KINDS.map(|kind| (VARIABLE_KIND_CONTEXT, kind));
    let tools = LIQUIFY_TOOLS.map(|tool| (LIQUIFY_TOOL_CONTEXT, tool));
    let objects = LIQUIFY_KINDS.map(|kind| (LIQUIFY_KIND_CONTEXT, kind));
    let stories = WORD_STORIES.map(|story| (WORD_STORY_CONTEXT, story));
    let styles = CLOSEST_STYLES.map(|(_, entry)| ("@msg", entry));
    let lists = VARIABLE_LIST_CONTEXTS.into_iter().chain(LIQUIFY_LIST_CONTEXTS);
    kinds.into_iter().chain(tools).chain(objects).chain(stories).chain(styles).chain(lists.map(|context| (context, "{0}, {1}"))).collect()
}

/// The [`message_part_rows`] that `lang` lacks, as `context: text`.
fn message_part_gaps(catalog: &I18n, lang: Lang) -> std::collections::BTreeSet<String> {
    let rows = message_part_rows().into_iter().filter(|(context, text)| catalog.get(lang, context, text).is_none());
    rows.map(|(context, text)| format!("{context}: {text}")).collect()
}

/// A kind, a tool or a list pattern of a message without a row in its own context is in the report.
#[test]
fn untranslated_report_checks_the_parts_of_messages() {
    let rows =
        "variable-kind\tUnknown\tUnbekannt\nvariable-list-two\t{0}, {1}\t{0} und {1}\nliquify-tool\tWarp\tVerkrümmen\n\tVisibility\tSichtbarkeit";
    let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalog.from_code("de").unwrap();
    let gaps = message_part_gaps(&catalog, de);
    for translated in ["variable-kind: Unknown", "variable-list-two: {0}, {1}", "liquify-tool: Warp"] {
        assert!(!gaps.contains(translated), "{translated:?} has a row");
    }
    for missing in [
        "variable-kind: Visibility",
        "variable-list-end: {0}, {1}",
        "liquify-kind: graphs",
        "liquify-list-two: {0}, {1}",
        "word-story: comments",
        "@msg: {asked} was drawn in {used}",
    ] {
        assert!(gaps.contains(missing), "the report skips {missing:?}");
    }
    assert_eq!(gaps.len() + 3, message_part_rows().len(), "every other row is listed: {gaps:?}");
}

/// The untranslated report checks the messages of the effects, of the crates whose errors the
/// engine and the effects pass on, and of the tools.
#[test]
fn untranslated_report_checks_every_message_crate() {
    let reported = reported_messages();
    let passed_on = [
        ("effects", "the SVG filter has no primitives"),
        ("color", "not a swatch library (.vcswatches or .gpl)"),
        ("render", "invalid scale {scale}"),
        ("three-d", "3D effects require one to ten lights"),
        ("eps-read", "the file names no plate"),
        ("import", "the image's size can't be read"),
        ("cut", "nothing to cut: the objects hold no paths (type, images, symbols and live art are left out)"),
        ("text-import", "not a Word document: its package has no main document part"),
        ("addons", "bridges need a cut path without live effects"),
        ("engine-base", "no active document"),
        ("flatten", "a document keeps at most {COMPOSITE_FONTS_MAX} composite fonts"),
        ("script", "the grants file would be too large"),
        ("script", "has a font without a style"),
        ("zip", "stopped before the archive was finished"),
    ];
    assert!(reported.contains(vectorcraft_tools::objects_on_path::CLICK_PATH), "the report skips the tools' statuses");
    for m in ["the shapes are too degenerate to combine", "the shapes cross themselves and each other too often to combine"] {
        assert!(reported.contains(m), "the report skips the path operation error {m}");
    }
    for (krate, m) in passed_on {
        assert!(message_literals_in(&[krate]).contains(m), "{krate}: {m}");
        assert!(reported.contains(m), "the report skips {krate}: {m}");
    }
}

#[test]
fn untranslated_report_includes_mesh_conversion_refusals() {
    let reported = reported_messages();
    let missing: Vec<_> = [
        "a compound path can't become a gradient mesh: release it first",
        "a path of several subpaths can't become a gradient mesh: release it first",
        "the stroke dot overlap check reached its work limit",
        "the stroke dot check couldn't determine which dots are visible",
        "an image changed by Perspective Distort or Free Distort can't become a gradient mesh",
    ]
    .into_iter()
    .filter(|reason| !reported.contains(*reason))
    .collect();
    assert!(missing.is_empty(), "the report skips mesh conversion reasons {missing:?}");
}

/// Banner Hems and Grommets' errors and the status of a recovery copy that failed without a folder
/// to name have an `@msg` row in every complete-message catalog.
#[test]
fn banner_and_recovery_messages_are_translated_in_every_complete_catalog() {
    let path = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../engine/src/cmd/addons/cutting/banner.rs");
    let code = std::fs::read_to_string(&path).unwrap_or_default();
    let mut messages = source_messages(&without_test_modules(&code), &[("bad(", 1)], &std::collections::BTreeMap::new());
    assert!(messages.len() >= 11, "scan found only {} banner messages: {messages:?}", messages.len());
    let recovery = "{saving} failed: {e}";
    assert!(message_literals_in(&["ui-egui"]).contains(recovery), "the scan skips {recovery:?}");
    messages.push(recovery.to_string());
    let catalog = shared();
    let mut missing = vec![];
    for code in COMPLETE_MESSAGES {
        let lang = lang(code);
        missing.extend(messages.iter().filter(|m| catalog.get(lang, "@msg", m).is_none()).map(|m| format!("{code}: {m}")));
    }
    assert!(missing.is_empty(), "{} banner and recovery messages have no @msg row:\n{}", missing.len(), missing.join("\n"));
}

/// The names [`MENU_KEEP_AS_IS`] lists are menu labels, and no catalog that keeps them in English
/// translates them.
#[test]
fn kept_menu_names_are_menu_labels_left_in_english() {
    let labels = menu_labels();
    for keep in MENU_KEEP_AS_IS {
        assert!(labels.iter().any(|(l, ..)| l == *keep), "`{keep}` isn't a menu label");
        for code in KEEPS_MENU_NAMES {
            assert!(!has(lang(code), keep), "{code}: `{keep}` is both kept and translated");
        }
    }
}

/// The scan reads the message of an error made with one of the engine's [`ERROR_HELPERS`] or with
/// an error enum's variant, `EngineError::Disabled`'s reason included: a literal or a `format!`
/// string, on the call's line or wrapped over several lines, in the same template form as the
/// catalogs' rows. It does not read a call whose name ends in a helper's name (`is_bad(`), a method
/// call (`.err(`), `std::io::Error::new`, one of [`NAME_VARIANTS`], `EngineError::Disabled`'s
/// command id or a call in a comment. A `//` or `/*` inside a string or a raw string, or after a
/// character literal such as `'"'`, does not start a comment. Without the helpers, the scan reads
/// only the four variants in this source.
#[test]
fn message_scan_reads_error_helpers_and_variants() {
    let code = r##"
fn width(p: &Value, cmd: &str, key: &str) -> Result<f64> {
    let w = p.get(key).and_then(Value::as_f64).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?;
    if w < 0.0 {
        return Err(bad(cmd, "the width can't be negative"));
    }
    let e = bad(
        "object.example",
        format!(
            "`{}` must be between {lo:.1} and {hi}, not {w}",
            key
        ),
    );
    let _ = bad(&format!("{cmd}, {key}"), "a comma in the first argument");
    let _ = is_bad(cmd, "not an error helper");
    let _ = r.err("not an error helper either");
    let _ = err(format!("can't open `{name}`: damaged"));
    let _ = PsError::Limit(format!("the {what} is nested too deep"));
    let _ = Error::Manifest("the manifest has no name".into());
    let _ = std::io::Error::new(kind, "not an error variant");
    let _ = PsError::Ps("not an error message", op);
    let _ = EngineError::UnknownCommand("not.an.error.message".into());
    let _ = EngineError::Disabled("not.a.reason".into(), "there is nothing to clear".into());
    let _ = EngineError::Disabled(C.into(), format!("the {kind} panel is locked"));
    // return Err(bad(cmd, "not an error: a commented-out call"));
    /* let _ = err("not an error: a call in a block comment");
       /* nested */ let _ = err("not an error: after a nested block comment"); */
    let _ = ('"', '\'', b'"', bad(cmd, "the width // the height"));
    let _ = (r#"a "/* raw string"#, |s: &'a str| -> Result<&'a str> { Err(bad(cmd, "the height is too large")) });
    Err(error("Select only dimensions"))
}
"##;
    let engine: Vec<_> = ERROR_HELPERS.iter().filter(|(c, _, _)| *c == "engine").map(|&(_, call, before)| (call, before)).collect();
    let found = source_messages(code, &engine, &Default::default());
    for want in [
        "`{key}` must be a number",
        "the width can't be negative",
        "`{_1}` must be between {lo} and {hi}, not {w}",
        "a comma in the first argument",
        "can't open `{name}`: damaged",
        "the {what} is nested too deep",
        "the manifest has no name",
        "there is nothing to clear",
        "the {kind} panel is locked",
        "the width // the height",
        "the height is too large",
        "Select only dimensions",
    ] {
        assert!(found.iter().any(|m| m == want), "{want} not in {found:#?}");
    }
    let named = |m: &String| m.contains("not an error") || m.contains("not.an.error") || m.contains("not.a.reason");
    assert!(!found.iter().any(named), "{found:#?}");
    let elsewhere = source_messages(code, &[], &Default::default());
    let in_variants = ["nested", "manifest", "nothing to clear", "panel is locked"];
    assert!(elsewhere.len() == 4 && elsewhere.iter().all(|m| in_variants.iter().any(|w| m.contains(w))), "{elsewhere:#?}");
}

/// The scan reads a message that an error or a status takes from a `&str` constant, by its name or
/// by its path, with `.into()`, `.to_string()` or nothing after it, and the constant declared in
/// another file. It does not read a constant that no error takes, a call of a name that a constant
/// also has, or a constant in a comment.
#[test]
fn message_scan_reads_messages_held_in_constants() {
    let declared = r#"
pub(crate) const TOO_LARGE: &str = "the selection is too large to hand over";
pub const SLOW: &'static str = "time budget";
const UNUSED: &str = "not an error: a constant no error takes";
const fn NOT_A_STR() -> u32 { 0 }
// const COMMENTED: &str = "not an error: a constant in a comment";
"#;
    let code = r#"
fn run() -> Result<()> {
    let _ = Error::Limit(crate::runtime::TOO_LARGE.into());
    let _ = Err(Error::Limit(SLOW.to_string()));
    let _ = Err(COMMENTED);
    let _ = Err(SLOW(3));
    Ok(())
}
"#;
    let mut consts = std::collections::BTreeMap::new();
    for (name, value) in str_consts(declared) {
        consts.entry(name).or_insert_with(Vec::new).push(value);
    }
    assert_eq!(consts.keys().collect::<Vec<_>>(), ["SLOW", "TOO_LARGE", "UNUSED"]);
    let found: std::collections::BTreeSet<String> = source_messages(code, &[], &consts).into_iter().collect();
    assert_eq!(found.iter().collect::<Vec<_>>(), ["the selection is too large to hand over", "time budget"]);
    assert!(source_messages(code, &[], &Default::default()).is_empty());
}

/// A message split over lines with a `\` at the end of a line is read as Rust reads it: the line
/// break and the next line's leading whitespace are dropped, with LF and CRLF line endings, in a
/// constant and in a literal an error takes.
#[test]
fn message_scan_joins_a_literal_continued_on_the_next_line() {
    for eol in ["\n", "\r\n"] {
        let declared = format!("const LONG: &str = \"too many elements: \\{eol}     drawn as a plain group\";{eol}");
        let consts = std::collections::BTreeMap::from_iter(str_consts(&declared).into_iter().map(|(name, value)| (name, vec![value])));
        assert_eq!(consts.get("LONG"), Some(&vec!["too many elements: drawn as a plain group".to_string()]), "{eol:?}");
        let code = format!("fn run() {{ let _ = Err(\"the file \\{eol}\t\t is too large\"); let _ = Err(LONG); }}{eol}");
        let found: std::collections::BTreeSet<String> = source_messages(&code, &[], &consts).into_iter().collect();
        assert_eq!(found.iter().collect::<Vec<_>>(), ["the file is too large", "too many elements: drawn as a plain group"], "{eol:?}");
    }
}

/// The scan reads each of Rust's character escapes in a message as the character Rust gives it
/// (https://doc.rust-lang.org/reference/tokens.html#character-escapes), and stops at the literal's
/// own closing quote, not at an escaped one.
#[test]
fn message_scan_decodes_rust_character_escapes() {
    let cases = [
        (r#"a\rb" tail"#, "a\rb"),
        (r#"a\0b""#, "a\0b"),
        (r#"\x41\x7f\x7F""#, "A\x7f\x7f"),
        (r#"caf\u{e9}""#, "café"),
        (r#"caf\u{E_9}""#, "café"),
        (r#"\u{1F600}\u{10_FFFF}\u{0}""#, "\u{1F600}\u{10FFFF}\0"),
        (r#"a\\b""#, "a\\b"),
        (r#"say \"hi\"" tail"#, "say \"hi\""),
        (r#"it\'s""#, "it's"),
        (r#"\n\t""#, "\n\t"),
    ];
    let wrong: Vec<_> = cases.iter().filter(|(body, text)| string_literal(body).as_deref() != Some(*text)).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    let found = source_messages(r#"fn run() { let _ = Err("bad \x41 value \u{e9}"); }"#, &[], &Default::default());
    assert_eq!(found, ["bad A value é"]);
}

/// A literal with an escape Rust does not accept is not read as a message: an unknown letter, `\x`
/// with fewer than two hex digits or above `7F`, and `\u` without braces, without digits, with a
/// leading underscore, with more than six digits, or naming a surrogate or a value above `10FFFF`.
#[test]
fn message_scan_rejects_invalid_rust_escapes() {
    let bodies = [
        r#"bad \q""#,
        r#"bad \x4""#,
        r#"bad \x4g""#,
        r#"bad \x80""#,
        r#"bad \x+1""#,
        concat!(r"bad \u", "00e9\""),
        r#"bad \u{""#,
        r#"bad \u{}""#,
        r#"bad \u{_e9}""#,
        r#"bad \u{e9""#,
        r#"bad \u{D800}""#,
        r#"bad \u{110000}""#,
        r#"bad \u{1234567}""#,
    ];
    let read: Vec<_> = bodies.iter().filter(|body| string_literal(body).is_some()).collect();
    assert!(read.is_empty(), "{read:?}");
    let code = r#"fn run() { let _ = Err("bad \q value"); let _ = Err("bad \u{D800} value"); let _ = Err("good value"); }"#;
    assert_eq!(source_messages(code, &[], &Default::default()), ["good value"]);
}

/// The undo scan reads a step name or a `format!` template written as a raw string (`r"…"`,
/// `r#"…"#`, `r##"…"##`) as Rust reads it: up to the quote followed by the literal's own number of
/// `#`, with its backslashes kept (https://doc.rust-lang.org/reference/tokens.html#raw-string-literals).
/// `Session::edit_named` templates are read the same way.
#[test]
fn undo_scan_reads_raw_step_names() {
    let (mut names, mut formatted) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for e in [
        r#"r"Move path""#,
        r##"r#"Move "named" path"#"##,
        r###"r##"Move "#tag" path"##"###,
        r#"r"Move\npath""#,
        r##"if copy { r#"Copy "it""# } else { "Move it" }"##,
        r##"format!(r#"Move "named" {n}"#, n = 2)"##,
    ] {
        label_literals(e, 0, &[], &mut names, &mut formatted);
    }
    let want = ["Copy \"it\"", "Move \"#tag\" path", "Move \"named\" path", "Move it", "Move path", "Move\\npath"];
    assert_eq!(names.iter().collect::<Vec<_>>(), want);
    assert_eq!(formatted.iter().collect::<Vec<_>>(), ["Move \"named\" {n}"]);
    assert_eq!(leading_text(r##"r#"Move "{0}" layers"#, count)"##).as_deref(), Some("Move \"{0}\" layers"));
    assert_eq!(leading_text(r#""Move {0} layers", count)"#).as_deref(), Some("Move {0} layers"));
    assert_eq!(leading_text(r#"br"Move", count)"#), None);
}

/// The message scan reads a raw string where it reads a message: after `Err(`, as an error
/// variant's message and in `#[error(…)]`, as an error helper's argument, as a `&str` constant's
/// value, and as the `format!` string a `.map_err` closure returns. Its quotes and backslashes stay
/// as written, and only the `format!` string's `{e}` is a placeholder.
#[test]
fn message_scan_reads_raw_strings() {
    let code = r####"
fn run() -> Result<()> {
    let _ = Err(r"the file is missing");
    let _ = Err(r"the C:\temp folder is missing");
    let _ = Error::Manifest(r#"the "named" file is missing"#);
    let _ = bad(cmd, r#"the file is missing, {really}"#);
    let _ = Err(LOST);
    let _ = Err(QUOTED);
    load().map_err(|e| format!(r##"the "#tag" file failed: {e}"##))?;
    Ok(())
}
#[derive(Error)]
enum Failure {
    #[error(r#"the "named" file is lost: {0}"#)]
    Lost(String),
}
"####;
    let declared = r##"const LOST: &str = r"the file is lost"; const QUOTED: &'static str = r#"the "named" file is lost"#;"##;
    let consts = str_consts(declared);
    let want = [("LOST", "the file is lost"), ("QUOTED", "the \"named\" file is lost")];
    assert_eq!(consts.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect::<Vec<_>>(), want);
    let consts = std::collections::BTreeMap::from_iter(consts.into_iter().map(|(name, value)| (name, vec![value])));
    let found: std::collections::BTreeSet<String> = source_messages(code, &[("bad(", 1)], &consts).into_iter().collect();
    let want = [
        "the \"#tag\" file failed: {e}",
        "the \"named\" file is lost",
        "the \"named\" file is lost: {0}",
        "the \"named\" file is missing",
        "the C:\\temp folder is missing",
        "the file is lost",
        "the file is missing",
        "the file is missing, {{really}}",
    ];
    assert_eq!(found.iter().collect::<Vec<_>>(), want);
}

/// Byte strings and C strings, raw or not, are not text: the scan reads none of them as a message
/// or a step name.
#[test]
fn message_scan_skips_byte_and_c_strings() {
    let e = r##"(b"byte error", br#"byte "error""#, c"C error", cr"C error", "text error")"##;
    assert_eq!(string_literals(e, |_, _| true), ["text error"]);
    let code = r##"fn run() { let _ = Err(b"byte error"); let _ = Err(br#"byte "error""#); let _ = Err(c"C error"); }"##;
    assert!(source_messages(code, &[], &Default::default()).is_empty());
    let (mut names, mut formatted) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for e in [r#"b"Move""#, r##"br#"Move"#"##, r#"c"Move""#, r#"format!(b"Move {n}")"#] {
        label_literals(e, 0, &[], &mut names, &mut formatted);
    }
    assert!(names.is_empty() && formatted.is_empty(), "{names:?} {formatted:?}");
}

/// A comma, bracket, semicolon, quote, `return` or backslash inside a raw string is text, not
/// syntax: an error helper's message is the argument after the raw one, a statement ends at the
/// `;` after a raw string, a closure's raw string holds no `return`, and the raw string is emptied
/// whole before the scan looks for a local's name.
#[test]
fn message_scan_reads_past_raw_strings() {
    let code = r###"fn run() { let _ = bad(r#"command ", other"#, r"the second argument is the error"); }"###;
    assert_eq!(source_messages(code, &[("bad(", 1)], &Default::default()), ["the second argument is the error"]);
    assert_eq!(statement(r##"r#"note "; still text"#; tail"##), r##"r#"note "; still text"#"##);
    assert_eq!(statement(r#"(';', ")") ; tail"#), r#"(';', ")") "#);
    let code = r###"
fn run() -> Result<()> {
    let fail = |e| { let note = r#"note "; still text"#; format!("the file failed: {e}") };
    load().map_err(fail)?;
    open().map_err(|e| {
        let note = r##"name"; return "fake" {x}"##;
        format!("the file could not be opened: {e}")
    })?;
    Ok(())
}
"###;
    let found: std::collections::BTreeSet<String> = source_messages(code, &[], &Default::default()).into_iter().collect();
    assert_eq!(found.iter().collect::<Vec<_>>(), ["the file could not be opened: {e}", "the file failed: {e}"]);
    assert_eq!(without_strings(r###"let note = r#"a "used_name" {x}"#; note"###), r##"let note = r#""#; note"##);
    assert_eq!(without_strings(r###"x(r#"a\"#, "b\"c", y)"###), r##"x(r#""#, "", y)"##);
    assert_eq!(without_strings(r#"f('"', "a")"#), r#"f('"', "")"#);
}

/// A marker, an error variant, a `.map_err` or an error helper call written inside a string literal
/// is text, not code: the scan reads no message from it, while the same call outside a literal
/// still gives its message.
#[test]
fn message_scan_skips_calls_inside_string_literals() {
    let code = r####"
const SAMPLE: &str = r##"Err(r#"sample error"#)"##;
const VARIANT: &str = r##"Error::Lost(r#"variant error"#)"##;
const CLOSURE: &str = r##"load().map_err(|e| format!(r#"closure error {e}"#))"##;
const HELPER: &str = r##"bad(cmd, r#"helper error"#)"##;
fn run() -> Result<()> {
    let _ = Err(r#"real error"#);
    Ok(())
}
"####;
    let found = source_messages(code, &[("bad(", 1)], &Default::default());
    assert_eq!(found, ["real error"]);
}

/// A bracket in a character literal among a `format!`'s arguments does not end them: the scan
/// removes the arguments up to the `format!`'s own closing parenthesis.
#[test]
fn format_args_end_at_the_closing_parenthesis() {
    assert_eq!(without_format_args(r#"format!("", ')', x) + why"#), "format!() + why");
    assert_eq!(without_format_args(r#"format!("", f(x)[0]) + why"#), "format!() + why");
}

/// The scan reads the message of each of the plug-in host's [`ERROR_HELPERS`]: a literal, a
/// `format!` string with or without a `&` before it, after the location of `out_err` (a
/// `format!` string too), the number and range of `in_range`, the number and location of `unit`,
/// and the block of `.read_packed`, a method. It does not read a value that isn't a literal, a
/// key's name alone, a call with too few arguments, a helper's declaration or a call whose name
/// ends in a helper's name.
#[test]
fn message_scan_reads_plugin_helpers() {
    let code = r#"
fn check(k: &str) -> Result<()> {
    let bad = |what: &str| Err(Error::Manifest(format!("parameter `{k}`: {what}")));
    let wrong = |what: &str| Error::Params(format!("`{k}` must be {what}"));
    let _ = bad("bad range");
    let _ = bad(&format!("`maxLength` must be 1-{MAX_TEXT}, and the default no longer"));
    let _ = wrong("a number");
    let _ = wrong(&format!("a list of {min_items} to {max_items} numbers"));
    let _ = out_err(at, "`opacity` must be a number");
    let _ = out_err(&format!("{at}.{k}"), format!("unknown key `{k}`; the keys here are {}", keys.join(", ")));
    let _ = out_err(at, e);
    let _ = live.read_packed(packed, "the output", limits.max_output_bytes);
    let _ = in_range(l, 0.0, 100.0, at, "a color component");
    let _ = unit(*x, &format!("{at}.plates"), "a plate");
    let _ = unit(s.tint, &format!("{at}.tint"), "`tint`");
    let _ = unit(r);
    let _ = not_bad("not an error helper");
    Err(wrong())
}
fn wrong(&self) -> String { String::new() }
"#;
    let plugins: Vec<_> = ERROR_HELPERS.iter().filter(|(c, _, _)| *c == "plugins").map(|&(_, call, before)| (call, before)).collect();
    let found: std::collections::BTreeSet<String> = source_messages(code, &plugins, &Default::default()).into_iter().collect();
    let want = [
        "`maxLength` must be 1-{MAX_TEXT}, and the default no longer",
        "`opacity` must be a number",
        "`{k}` must be {what}",
        "a color component",
        "a list of {min_items} to {max_items} numbers",
        "a number",
        "a plate",
        "bad range",
        "parameter `{k}`: {what}",
        "the output",
        "unknown key `{k}`; the keys here are {_1}",
    ];
    assert_eq!(found.iter().collect::<Vec<_>>(), want);
}

/// A constant's name reads the text the file declares under it, else every text the files of its
/// own crate declare under it, else every text any scanned crate declares under it: an engine
/// reader's error does not read the Scripts menu's headers, which are constants of the same names
/// in another crate.
#[test]
fn message_scan_reads_constants_of_the_file_and_its_crate() {
    use std::collections::{BTreeMap, BTreeSet};
    let jxl = str_consts(r#"const TRUNCATED: &str = "the JPEG XL file is cut short"; const LIMIT: &str = "the image is too large";"#);
    let pcx = str_consts(r#"const TRUNCATED: &str = "the PCX file is cut short";"#);
    let menu = str_consts(r#"const TRUNCATED: &str = "Some scripts were not listed"; const SHARED: &str = "a message of another crate";"#);
    let gather = |files: &[&Vec<(String, String)>]| {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, value) in files.iter().copied().flatten() {
            map.entry(name.clone()).or_default().push(value.clone());
        }
        map
    };
    let engine = gather(&[&jxl, &pcx]);
    let everywhere = gather(&[&jxl, &pcx, &menu]);
    let code =
        "fn f() -> Result<()> { Err(TRUNCATED.into()) }\nfn g() -> Result<()> { Err(LIMIT.into()) }\nfn h() -> Result<()> { Err(SHARED.into()) }";
    let found = |own: &[(String, String)], in_crate: &BTreeMap<String, Vec<String>>| -> BTreeSet<String> {
        source_messages(code, &[], &scoped_consts(own, in_crate, &everywhere)).into_iter().collect()
    };
    let in_jxl = ["a message of another crate", "the JPEG XL file is cut short", "the image is too large"];
    assert_eq!(found(&jxl, &engine).iter().collect::<Vec<_>>(), in_jxl);
    let in_engine = ["a message of another crate", "the JPEG XL file is cut short", "the PCX file is cut short", "the image is too large"];
    assert_eq!(found(&[], &engine).iter().collect::<Vec<_>>(), in_engine);
    assert_eq!(found(&[], &BTreeMap::new()).len(), 5);
    let scanned = message_literals();
    for header in [crate::scripts_menu::TRUNCATED, crate::scripts_menu::UNREADABLE] {
        assert!(!scanned.contains(header), "{header}");
    }
}

/// The scan reads the errors the script interpreter throws at a script with a method of any
/// receiver, `&format!` strings included, and not a call of a longer name.
#[test]
fn message_scan_reads_script_interpreter_errors() {
    let code = r#"
fn f(i: &mut Interp, interp: &mut Interp) -> JsResult<Value> {
    let _ = i.type_error(&format!("{what}: the object is not a File or a Folder"));
    let _ = interp.throw(ErrorType::Range, "File.seek: the mode must be 0, 1 or 2");
    let _ = self.error("the path has an empty step");
    let _ = self.throw_host(t, "not an error: a longer name");
    let _ = throw_type_error(interp, "not an error: a function");
    let _ = self.reject_bool(throw, &k, "the object is not extensible");
    let _ = self.reject(throw, &key("length"), "it is read-only");
    Ok(Value::Undefined)
}
"#;
    let js: Vec<_> = ERROR_HELPERS.iter().filter(|(c, _, _)| *c == "js").map(|&(_, call, before)| (call, before)).collect();
    let found = source_messages(code, &js, &Default::default());
    assert_eq!(
        found,
        [
            "{what}: the object is not a File or a Folder",
            "File.seek: the mode must be 0, 1 or 2",
            "the path has an empty step",
            "the object is not extensible",
            "it is read-only"
        ]
    );
}

/// The scan reads the message a `.map_err` closure returns, a literal, a `format!` string or a
/// constant, whatever the closure's parameter, from each branch of an `if` and each arm of a
/// `match`, and given to a variant of an enum whose name ends in `Fail`, and not a closure that
/// passes the error on, a `json!` value's keys, nor the steps of a script result's path
/// ([`NOT_MESSAGES`]).
#[test]
fn message_scan_reads_map_err_closures() {
    let code = r#"
fn f(text: &str, n: usize) -> Result<u32, String> {
    let doc = parse(text).map_err(|e| format!("the filter isn't valid XML: {e}"))?;
    let a = at(doc).map_err(|place| format!("[{i}]{place}"))?;
    let b = at(doc).map_err(|place| format!(".{k}{place}"))?;
    let c = at(doc).map_err(|e| format!("{name}: {e}"))?;
    let n = u32::try_from(n).map_err(|_| "too many blocks".to_string())?;
    let m = u16::try_from(n).map_err(move |(a, b)| LIMIT.into())?;
    let k = read(doc).map_err(|e| e.to_string())?;
    let j = read(doc).map_err(|e| bad(C, e))?;
    let i = read(doc).map_err(|e| if e == "{x}" { CUT_SHORT.into() } else { e })?;
    let h = read(doc).map_err(|e| match e {
        Error::Io(_) => "the file can't be read".to_string(),
        other => fail(json!({"objects": [other.to_string()]})),
    })?;
    let g = i32::try_from(n).map_err(|_| CompileFail::Syntax("the pattern is too large".into()))?;
    let f = read(doc).map_err(|e| {
        self.published = None;
        format!("the clipboard can't be read: {e}")
    })?;
    Ok(n)
}
"#;
    let consts =
        [("LIMIT", "the name is too long"), ("CUT_SHORT", "the book is cut short")].map(|(k, v)| (k.to_string(), vec![v.to_string()])).into();
    let want = [
        "the pattern is too large",
        "the filter isn't valid XML: {e}",
        "{name}: {e}",
        "too many blocks",
        "the name is too long",
        "the book is cut short",
        "the file can't be read",
        "the clipboard can't be read: {e}",
    ];
    assert_eq!(source_messages(code, &[], &consts), want);
    assert!(message_literals_in(&["color"]).contains("the color book is cut short"));
    assert!(message_literals_in(&["color"]).contains("not a swatch library: {e}"));
    assert!(message_literals_in(&["js"]).contains("regular expression too large"));
    assert!(message_literals_in(&["effects"]).contains("the SVG filter isn't valid XML: {e}"));
}

/// The scan reads the status messages a tool gives with `Action::Status`, by name or as a literal,
/// and leaves out the errors of a pointer event a client sends, of a tool option check and of the
/// tools' test support.
#[test]
fn message_scan_reads_tool_statuses() {
    use vectorcraft_tools::builder::{NO_REGION, SELECT_ALL_PATHS};
    use vectorcraft_tools::objects_on_path::{CLICK_PATH, SELECT_OBJECTS};
    let messages = tool_statuses();
    let literal = "Click a path, compound path, text object or image to fill with the selected shapes";
    for status in [CLICK_PATH, SELECT_OBJECTS, NO_REGION, SELECT_ALL_PATHS, literal] {
        assert!(messages.contains(status), "{status}");
    }
    for other in ["`space` must be doc or screen", "tool `{_1}`: {e}", "a Shape Builder merge gate is already waiting on this thread"] {
        assert!(!messages.contains(other), "{other}");
    }
}

/// The scan reads the message a `.map_err` closure gives with `return`, also from inside an `if`
/// branch or a `let` statement but not from a closure inside it, the last expression after a block
/// statement with no `;`, and the values a `let` statement gives a local that the closure returns,
/// and not those of a local the closure only passes elsewhere or writes into a format string, by
/// name or as a `format!` argument.
#[test]
fn message_scan_reads_returns_and_tails_and_skips_locals() {
    let code = r#"
fn f(text: &str) -> Result<u32, String> {
    let a = read(text).map_err(|_| {
        return "the file cannot be read".to_string();
    })?;
    let b = read(text).map_err(|e| {
        if e.is_io() {
            return format!("the disk failed: {e}");
        }
        e.to_string()
    })?;
    let c = read(text).map_err(|e| {
        if e.is_io() { cleanup(); }
        format!("the file is cut short: {e}")
    })?;
    let d = read(text).map_err(|e| {
        if e.is_io() { cleanup(); }
        let level = if e.is_io() { "warning" } else { "error" };
        log_failure(level, &e);
        format!("the file is not a library: {e}")
    })?;
    let g = read(text).map_err(|e| {
        let kind = match e.kind() {
            Kind::Gone => return GONE.into(),
            _ => { "some other kind" }
        };
        format!("the {kind} file is wrong")
    })?;
    let h = read(text).map_err(|e| {
        let name = e.name().unwrap_or_else(|| return "unnamed source");
        let note = e.note().map(move |n| { return "noted source" });
        format!("the source {name} is gone")
    })?;
    let k = read(text).map_err(|e| {
        let why = if e.is_deep() { format!("its objects are nested too deep ({e})") } else { e.to_string() };
        FormatError::NotVectorcraft(why)
    })?;
    let m = read(text).map_err(|e| {
        let level = if e.is_io() { "warning" } else { "error" };
        format!("the file failed with a {}", level)
    })?;
    Ok(a)
}
"#;
    let consts = [("GONE", "the file is gone")].map(|(k, v)| (k.to_string(), vec![v.to_string()])).into();
    let want = [
        "the file cannot be read",
        "the disk failed: {e}",
        "the file is cut short: {e}",
        "the file is not a library: {e}",
        "the file is gone",
        "the {kind} file is wrong",
        "the source {name} is gone",
        "its objects are nested too deep ({e})",
        "the file failed with a {_1}",
    ];
    assert_eq!(source_messages(code, &[], &consts), want);
}

/// The scan reads the messages of an error handler that a `.map_err(name)` names: a closure bound
/// to that name, up to its `;`, and a function of that name, each of its statements.
#[test]
fn message_scan_reads_named_map_err_handlers() {
    let code = r#"
fn encode(img: &Image) -> Result<Vec<u8>, String> {
    let fail = |e: gif::EncodingError| format!("GIF encoding failed: {e}");
    let gone = move |_| GONE.to_string();
    let size = if img.is_empty() { WRONG.into() } else { 0 };
    let mut enc = Encoder::new(img).map_err(fail)?;
    enc.write(img).map_err(fail)?;
    enc.check().map_err(gone)?;
    enc.close().map_err(unreadable)?;
    enc.into_inner().map_err(Error::Io)
}

fn unreadable(e: impl std::fmt::Display) -> String {
    let e = e.to_string();
    format!("the file can't be read: {e}")
}
"#;
    let consts = [("GONE", "the encoder is gone"), ("WRONG", "the image is wrong")].map(|(k, v)| (k.to_string(), vec![v.to_string()])).into();
    let want = ["GIF encoding failed: {e}", "the encoder is gone", "the file can't be read: {e}"];
    assert_eq!(source_messages(code, &[], &consts), want);
    let render = message_literals_in(&["render"]);
    assert!(render.contains("GIF encoding failed: {e}") && render.contains("JPEG encoding failed: {e}"));
    assert!(message_literals_in(&["engine"]).contains("Data Recovery can't keep copies in {path}: {e}"));
}

/// The list for translators has both sentences of an error with a count, each one whole.
#[test]
fn message_scan_reads_both_sentences_of_a_counted_error() {
    let engine = message_literals_in(&["engine"]);
    for m in [
        "page {page}: `{name}` has {n} page",
        "page {page}: `{name}` has {n} pages",
        "page {page}: `{file}` has {n} artboard",
        "page {page}: `{file}` has {n} artboards",
    ] {
        assert!(engine.contains(m), "the scan skips {m:?}");
    }
    for part in ["writes {others} other file with it", "writes {others} other files with it"] {
        assert!(engine.iter().any(|m| m.contains(part)), "the scan skips {part:?}");
    }
}

/// The scan reads the values of a local that a `.status(name)` shows, from the nearest `let` of
/// that name in the same function whose block is still open at the call: a `format!` string and
/// each arm of a `match`, a `'"'` arm included. It reads a local whose string holds `fn `. It
/// skips a local that no status shows, a `let` of the name in another function or in a block that
/// ended before the call, and a status given a value.
#[test]
fn message_scan_reads_locals_given_to_a_status() {
    let code = r#"
fn other() {
    let line = format!("the other function's line: {e}");
    log(line);
}

fn saved(app: &mut App, saving: &str, e: &str, place: Option<&str>) {
    let unused = format!("a line no status shows: {e}");
    let line = format!("{saving} failed: {e}");
    app.status(line);
    let line = match place {
        Some(folder) => format!("Couldn't save to {folder}: {e}"),
        None => "Couldn't save".to_string(),
    };
    log(&line);
    app.status(line);
    app.status(true);
}

fn scoped(app: &mut App) {
    let note = "Outer message";
    {
        let note = "Inner message";
        log(note);
    }
    app.status(note);
}

fn braced(app: &mut App) {
    let tip = "Kept open";
    log("}", '}', '\'', '\\');
    // }
    app.status(tip);
}

fn named(app: &mut App) {
    let line = "Invalid fn declaration";
    app.status(line);
}

fn quoted(app: &mut App, quote: char) {
    let line = match quote {
        '"' => "Double quote",
        _ => "Other quote",
    };
    app.status(line);
}
"#;
    let want = [
        "{saving} failed: {e}",
        "Couldn't save to {folder}: {e}",
        "Couldn't save",
        "Outer message",
        "Kept open",
        "Invalid fn declaration",
        "Double quote",
        "Other quote",
    ];
    assert_eq!(source_messages(code, &[], &std::collections::BTreeMap::new()), want);
    let ui = message_literals_in(&["ui-egui"]);
    for m in [
        "{saving} failed: {e}",
        "Couldn't save recovery data for {title}: {e}. Copies go to {folder}, the folder set in Preferences; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)",
        "Couldn't save recovery data for {title}: {e}. Copies go to {folder}, the default recovery folder; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)",
    ] {
        assert!(ui.contains(m), "the scan skips {m:?}");
    }
}

/// The scan reads the template of a message that [`fmt`] fills in, in the call that shows it, through a local, in an
/// error and through a constant. A template in `tl!` is a label, which [`tl_literals`] lists.
#[test]
fn message_scan_reads_the_templates_that_fmt_fills_in() {
    let code = r#"
fn show(app: &mut VectorcraftApp, name: &str) -> Result<(), String> {
    app.status(crate::i18n::fmt("“{name}” is being opened.", &[("name", name)]));
    app.status(i18n::fmt("Copied {code}", &[("code", name)]));
    let line = fmt("Couldn't save {title}: {error}", &[("title", name), ("error", name)]);
    app.status(line);
    app.status(crate::i18n::fmt(tl!("Shown {n} times"), &[("n", name)]));
    app.status(crate::i18n::fmt(MOVED, &[("folder", name)]));
    Err(crate::i18n::fmt("{family} can't be downloaded", &[("family", name)]))
}
"#;
    let consts = [("MOVED".to_string(), vec!["Moved to {folder}".to_string()])].into();
    let found: std::collections::BTreeSet<String> = source_messages(code, &[], &consts).into_iter().collect();
    let want = ["Copied {code}", "Couldn't save {title}: {error}", "Moved to {folder}", "{family} can't be downloaded", "“{name}” is being opened."];
    assert_eq!(found.iter().collect::<Vec<_>>(), want);
    let ui = message_literals_in(&["ui-egui"]);
    for m in ["“{name}” is being opened.", "Copied {code}", "Couldn't save {title} automatically: {error}"] {
        assert!(ui.contains(m), "the scan skips {m:?}");
    }
}

/// The scan leaves out each test module whose `cfg` is `test` or `all(test, …)`, also when more attributes or a `pub`
/// stand before its `mod`, and reads the code after it. It reads a declaration of a test file and a module that is not
/// only for tests.
#[test]
fn message_scan_skips_test_modules_with_any_test_cfg() {
    let code = "fn a() {}\n#[cfg(test)]\nmod tests_x;\n#[cfg(any(test, feature = \"x\"))]\nmod extra {}\n// #[cfg(test)] mod t {}\nfn b() -> &'static str { \"#[cfg(test)] mod t {}\" }\n";
    for module in ["#[cfg(test)]\nmod tests {", "#[cfg(all(test, not(target_arch = \"wasm32\")))]\nmod tests {", "#[cfg(all( test , unix))] mod t {"]
    {
        // The braces and quotes in the literals and the comments of a module do not end it.
        let body = "// a \"b\" }\n#[cfg(test)]\nmod inner {}\n/* } */ fn c() -> [&'static str; 2] { [\"}\", r#\"\"}\"#] }\nconst D: char = '}'; }";
        let text = format!("{code}{module} {body}\nfn d() {{}}\n{module} {body}\nfn e() {{}}\n");
        assert_eq!(without_test_modules(&text), format!("{code}\nfn d() {{}}\n\nfn e() {{}}\n"), "{module}");
    }
    assert_eq!(without_test_modules(code), code);

    let code = concat!(
        "fn a() {}\n#[cfg(test)]\nmod tests_x;\n#[cfg(test)]\n#[cfg(unix)]\npub(crate) mod tests_y;\n",
        "#[cfg(any(test, feature = \"x\"))]\nmod extra {}\nfn b() {}\n",
    );
    for module in [
        "#[cfg(test)]\nmod tests {",
        "#[cfg(all(test, not(target_arch = \"wasm32\")))]\nmod tests {",
        "#[cfg(all( test , unix))] mod t {",
        "#[cfg(test)]\n#[cfg(not(target_arch = \"wasm32\"))]\n#[allow(dead_code, reason = \"a ] here\")]\nmod tests {",
        "#[cfg(test)]\npub mod tests {",
        "#[cfg(test)]\n#[cfg(unix)]\npub(crate) mod tests {",
    ] {
        let test = format!("{module} fn c() {{ '}}'; \"}}\"; r#\"}}\"\"#; }} // }} isn't \"the end\n/* }} \" */ }}\n");
        assert_eq!(without_test_modules(&format!("{code}{test}")), format!("{code}\n"), "{module}");
        assert_eq!(without_test_modules(&format!("{code}{test}fn d() {{}}\n{test}")), format!("{code}\nfn d() {{}}\n\n"), "{module}");
    }
    assert_eq!(without_test_modules(code), code);
}

/// The scan reads the refusals `script.run`'s `param(msg)` gives, and not the arguments of a type's
/// own function of that name.
#[test]
fn message_scan_reads_script_run_param_refusals() {
    let code = r#"
fn f(p: &Value) -> Result<()> {
    let grays = Grays::param(C, p)?;
    let pick = Pick::param(p, C)?;
    let _ = cmd::bad(C, "the name is too long");
    Err(param("`path` is empty"))
}
"#;
    let engine: Vec<_> = ERROR_HELPERS.iter().filter(|(c, _, _)| *c == "engine").map(|&(_, call, before)| (call, before)).collect();
    let consts = [("C".to_string(), vec!["view.proofSetup".to_string()])].into();
    assert_eq!(source_messages(code, &engine, &consts), ["the name is too long", "`path` is empty"]);
}

/// What the parameter schema's error says a value of `ty` must be, for `bad`, a value of another
/// type.
fn schema_expected(ty: vectorcraft_apischema::Type, bad: serde_json::Value) -> String {
    use vectorcraft_apischema::{Param, ParamSchema, Problem};
    let params: &'static [Param] = Box::leak(Box::new([Param::new("v", ty)]));
    let refused = ParamSchema::new(params, "").validate(&serde_json::json!({ "v": bad }));
    match refused {
        Err(e) => match e.problem {
            Problem::WrongType { expected, .. } => expected,
            other => panic!("{ty:?} refused {other:?}, not a value of the wrong type"),
        },
        Ok(_) => panic!("{ty:?} took a value of another type"),
    }
}

/// `text` with each of `values`, found in order, written as the next unnamed placeholder.
fn with_placeholders(text: &str, values: &[&str]) -> String {
    let (mut out, mut rest) = (String::new(), text);
    for (n, value) in values.iter().enumerate() {
        let at = rest.find(value).unwrap_or_else(|| panic!("{text:?} does not hold {value:?}"));
        out.push_str(&rest[..at]);
        out.push_str(&format!("{{_{}}}", n + 1));
        rest = &rest[at + value.len()..];
    }
    out + rest
}

/// The phrase the parameter schema's error builds for a number's range and unit, an integer's
/// range, a choice of names and a value with no range is one [`SCHEMA_PHRASES`] lists, with the
/// schema's own values as placeholders.
#[test]
fn schema_phrases_hold_what_the_schema_error_says() {
    use vectorcraft_apischema::{Bound, Type};
    let cases: [(Type, serde_json::Value, &[&str]); 7] = [
        (Type::NUMBER, "x".into(), &[]),
        (Type::Number { min: Some(Bound::Inclusive(1.5)), max: Some(Bound::Inclusive(2.5)), unit: None }, "x".into(), &["1.5", "2.5"]),
        (Type::Number { min: Some(Bound::Exclusive(1.5)), max: Some(Bound::Inclusive(2.5)), unit: Some("pt") }, "x".into(), &["1.5", "2.5", "pt"]),
        (Type::Number { min: None, max: Some(Bound::Exclusive(2.5)), unit: Some("deg") }, "x".into(), &["2.5", "deg"]),
        (Type::Integer { min: Some(3), max: None }, "x".into(), &["3"]),
        (Type::Enum(&["left", "right"]), true.into(), &["\"left\", \"right\""]),
        (Type::Array(&Type::String), "x".into(), &[]),
    ];
    for (ty, bad, values) in cases {
        let phrase = with_placeholders(&schema_expected(ty, bad), values);
        assert!(SCHEMA_PHRASES.contains(&phrase.as_str()), "{ty:?}: SCHEMA_PHRASES lacks {phrase:?}");
    }
}

/// The phrases a parameter schema's error uses for what a value must be, as `@msg` sources: one
/// for each type, and for a number each range and unit form.
const SCHEMA_PHRASES: &[&str] = &[
    "a number",
    "a number >= {_1}",
    "a number > {_1}",
    "a number <= {_1}",
    "a number < {_1}",
    "a number {_1} to {_2}",
    "a number >= {_1} and < {_2}",
    "a number > {_1} and <= {_2}",
    "a number > {_1} and < {_2}",
    "a number ({_1})",
    "a number >= {_1} ({_2})",
    "a number > {_1} ({_2})",
    "a number <= {_1} ({_2})",
    "a number < {_1} ({_2})",
    "a number {_1} to {_2} ({_3})",
    "a number >= {_1} and < {_2} ({_3})",
    "a number > {_1} and <= {_2} ({_3})",
    "a number > {_1} and < {_2} ({_3})",
    "an integer",
    "an integer >= {_1}",
    "an integer <= {_1}",
    "an integer {_1} to {_2}",
    "true or false",
    "a string",
    "one of {_1}",
    "an object id (a non-negative integer)",
    "a list of object ids",
    "a color (a string, [r, g, b] or an object)",
    "[x, y] (two numbers)",
    "an object",
    "a list",
];

/// Whether `text` holds `word` with no ASCII letter, digit or underscore right before or after it,
/// so `true` counts in `true이거나` but not in `untrue`.
fn holds_ascii_word(text: &str, word: &str) -> bool {
    let joins = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back().is_none_or(|c| !joins(c));
        let after = text[at + word.len()..].chars().next().is_none_or(|c| !joins(c));
        before && after
    })
}

/// The command ids that `s` names outside its backticked spans, such as `assets.list` or
/// `window.panel.dock`: words of two or more dot-separated parts, each an ASCII letter or digit
/// run that starts with a lowercase letter.
fn command_ids(s: &str) -> Vec<&str> {
    let mut ids = Vec::new();
    for part in s.split('`').step_by(2) {
        for word in part.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')) {
            let word = word.trim_end_matches('.');
            let segments: Vec<&str> = word.split('.').collect();
            let dotted = segments.len() > 1
                && segments
                    .iter()
                    .all(|seg| seg.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && seg.chars().all(|c| c.is_ascii_alphanumeric()));
            if dotted && word != "e.g" && word != "i.e" {
                ids.push(word);
            }
        }
    }
    ids
}

/// Languages whose catalogs translate status and error messages; [`untranslated_report`] lists
/// the messages each one lacks.
const COMPLETE_MESSAGES: &[&str] = &[
    "cs", "de", "el", "es", "fr", "hi", "hu", "it", "ja", "ka", "ko", "pl", "pt-br", "ru", "sv", "uk", "vi", "zh-hans", "zh-hant", "fi", "tr", "ca",
    "nl", "da", "id", "bg", "gu", "fa", "ar", "he", "ta",
];

/// Crates whose errors, status messages, and warnings reach the user, including those the engine and effects pass on.
/// Path operation errors come from craft-libs ([`path_op_messages`]), and the tools'
/// statuses have a scan of their own ([`tool_statuses`]).
const MESSAGE_CRATES: &[&str] = &[
    "ui-egui",
    "engine",
    "doc",
    "format",
    "svg",
    "pdf",
    "eps",
    "eps-read",
    "import",
    "text",
    "text-import",
    "plugins",
    "metafile",
    "cad",
    "cut",
    "trace",
    "js",
    "effects",
    "color",
    "render",
    "three-d",
    "freehand",
    "ui-dialogs",
    "addons",
    "engine-base",
    "flatten",
    "script",
    "zip",
];

/// Where a message literal starts: a status, an error value, an `io::Error`'s text, a `thiserror` message.
const MESSAGE_MARKERS: &[&str] = &[
    ".status(",
    ".status_first(",
    "ui.status = ",
    "status = ",
    "Other(",
    "Error::other(",
    "Err(",
    "ok_or(",
    "ok_or_else(|| ",
    "#[error(",
    "Toast::own(",
];

/// The calls whose first argument is a message with `{name}` places: `format!` and [`fmt`], by each path to it.
const TEMPLATE_CALLS: [&str; 4] = ["format!(", "crate::i18n::fmt(", "i18n::fmt(", "fmt("];

/// Helpers that make an error from a message, by crate, with the number of arguments before the
/// message: the engine's `bad(cmd, msg)` (`EngineError::BadParams`), `err(msg)` (`cmd/fileio`)
/// and `error(msg)` (`cmd/dimension.rs`), the same `err(msg)` and `bad(cmd, msg)` in the importers and the crates split
/// from the engine, the script host's `fail(msg)` (`files.rs`, `dollar.rs`), `error(msg)` for the messages the script
/// `File` object's own code throws (`files.rs`), `bad(what)` for a dialog's description (`scriptui.rs`),
/// `refused(msg, path)` for a file it does not open (`dom/save_options.rs`) and `.over(limit)` for a limit a run passes
/// (`run.rs`), `param(msg)` for `script.run`'s parameters (`cmd/scripts.rs`), the PDF writer's `bad(why)` (`forms.rs`) and `failed(why)` (`encrypt.rs`, `linearize.rs`), the
/// plug-in host's `bad(what)` (a parameter's spec and dialog keys), `wrong(what)` (a parameter's
/// value), `out_err(at, msg)` (plug-in output), `in_range(x, lo, hi, at, what)` and
/// `unit(x, at, what)` (a painted effect's numbers) and `.read_packed(packed, what, max)` (the block
/// a plug-in returned), and the script interpreter's methods that throw an error at a script:
/// `.type_error(msg)`, `.throw(kind, msg)` and the XPath evaluator's `.error(msg)`, with the reasons
/// it gives for a property it cannot define or assign (`.reject_bool(throw, key, why)` and
/// `.reject(throw, key, why)`), and the interface's `unavailable(tool, reason)` (a tool's place that
/// no toolbar can show, which Help puts in the status bar), `tell(app, msg)` (Compare Fonts) and `let label = format!(…)`, also as
/// `let label = if converts { format!(…)` for a drawing that is converted first, the name of a job
/// that the status bar and the progress window show with `…` after it (`opening.rs`, `io/save.rs`). A helper that starts with `.` is a method of any receiver; any other
/// is a function, not a type's own function of the same name (`Grays::param(C, p)`).
const ERROR_HELPERS: &[(&str, &str, usize)] = &[
    ("engine", "bad(", 1),
    ("engine", "err(", 0),
    ("engine", "error(", 0),
    ("engine", "fail(", 0),
    ("engine", "value(", 0),
    ("engine", "param(", 0),
    ("addons", "bad(", 1),
    ("engine-base", "bad(", 1),
    ("flatten", "bad(", 1),
    ("script", ".over(", 0),
    ("script", "bad(", 0),
    ("script", "error(", 0),
    ("script", "fail(", 0),
    ("script", "refused(", 0),
    ("import", "err(", 0),
    ("text-import", "bad(", 1),
    ("pdf", "bad(", 0),
    ("pdf", "failed(", 0),
    ("plugins", "bad(", 0),
    ("plugins", "wrong(", 0),
    ("plugins", "out_err(", 1),
    ("plugins", "in_range(", 4),
    ("plugins", "unit(", 2),
    ("plugins", ".read_packed(", 1),
    ("js", ".type_error(", 0),
    ("js", ".throw(", 1),
    ("js", ".error(", 0),
    ("js", ".reject_bool(", 2),
    ("js", ".reject(", 2),
    ("ui-egui", "unavailable(", 1),
    ("ui-egui", "tell(", 1),
    ("ui-egui", "let label = format!(", 0),
    ("ui-egui", "let label = if converts { format!(", 0),
];

/// Error variants whose first argument is a name, not a message: a command id
/// (`EngineError::UnknownCommand`) and a PostScript error name (`PsError::Ps`).
const NAME_VARIANTS: &[&str] = &["UnknownCommand", "Ps"];

/// Error variants whose message follows other arguments, with the number of arguments before it:
/// `EngineError::Disabled(command id, reason)`.
const LATER_MESSAGE_VARIANTS: &[(&str, usize)] = &[("Disabled", 1)];

/// Messages that are signals, not text for people, the name of a plug-in export that an error
/// message holds (`vc_manifest points outside memory`), the steps of the path to a script
/// result's part that an error message holds (`vc.run: the result{place} is too large for a script`),
/// labels made of names alone (`panels/retype.rs`, `dialogs/plugin_archive.rs`), an error's code or message with the
/// detail after it (`engine-base/src/error.rs`, `script/src/dom/save_options.rs`), a mark the engine reads and takes
/// off again (`cmd/plugin.rs`), and a font error that gets the name it is about on the line after it, whose first line
/// is translated by itself (`font_collection.rs`, `font_import/several.rs`).
const NOT_MESSAGES: &[&str] = &[
    "quit",
    "cancelled",
    "vc_manifest",
    "[{i}]{place}",
    ".{k}{place}",
    "{name}: {family}",
    "{file}{folder}",
    "{code}: {0}",
    "{message}: {path}",
    "{FOLDER_DENIAL_MARK}{reason}",
    "{error}{separator}{}",
    "{error}{separator}{name}",
];

/// Every status and error message literal in [`MESSAGE_CRATES`] and every tool's status
/// ([`tool_statuses`]), test modules aside, as catalog templates: `{}` becomes `{_1}`, `{_2}` …
/// and format specs are dropped (`{n:?}` → `{n}`), and the braces of a message that is not a
/// format string are doubled.
pub fn message_literals() -> std::collections::BTreeSet<String> {
    let mut out = message_literals_in(MESSAGE_CRATES);
    out.extend(tool_statuses());
    out
}

/// The message literals of [`message_literals`] in the crates `names` alone.
fn message_literals_in(names: &[&str]) -> std::collections::BTreeSet<String> {
    marked_literals_in(names, MESSAGE_MARKERS)
}

/// The messages the tools put in the status bar with `Action::Status(…)`. The tools' error values
/// answer the control channel, so they are left out.
fn tool_statuses() -> std::collections::BTreeSet<String> {
    marked_literals_in(&["tools"], &["Action::Status("])
}

/// The message literals after `markers`, and the others [`source_messages`] finds, in the crates
/// `names`.
fn marked_literals_in(names: &[&str], markers: &[&'static str]) -> std::collections::BTreeSet<String> {
    let crates = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = std::collections::BTreeSet::new();
    let mut files = vec![];
    let mut stack: Vec<_> = names.iter().map(|c| crates.join(c).join("src")).collect();
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    stack.push(path);
                }
            } else if name.ends_with(".rs")
                && !name.starts_with("tests")
                && !name.ends_with("_tests.rs")
                && !(d == crates.join("ui-egui").join("src") && name == "control.rs")
            {
                // Control replies are English protocol data, never status-bar messages
                // (see i18n's module contract). Engine messages are scanned in their own crates.
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                files.push((path, without_test_modules(&text)));
            }
        }
    }
    let crate_of = |path: &std::path::Path| names.iter().copied().find(|c| path.starts_with(crates.join(c))).unwrap_or("");
    let declared: Vec<_> = files.iter().map(|(path, text)| (crate_of(path), str_consts(text))).collect();
    let mut by_crate: std::collections::BTreeMap<&str, std::collections::BTreeMap<String, Vec<String>>> = std::collections::BTreeMap::new();
    let mut everywhere: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for (krate, consts) in &declared {
        let in_crate = by_crate.entry(*krate).or_default();
        for (name, value) in consts {
            in_crate.entry(name.clone()).or_default().push(value.clone());
            everywhere.entry(name.clone()).or_default().push(value.clone());
        }
    }
    let none = std::collections::BTreeMap::new();
    let crate_consts: std::collections::BTreeMap<&str, _> =
        by_crate.iter().map(|(krate, in_crate)| (*krate, scoped_consts(&[], in_crate, &everywhere).into_owned())).collect();
    for ((path, text), (krate, own)) in files.iter().zip(&declared) {
        let helpers: Vec<_> =
            ERROR_HELPERS.iter().filter(|(c, _, _)| path.starts_with(crates.join(c))).map(|&(_, call, before)| (call, before)).collect();
        let consts = scoped_consts(own, crate_consts.get(krate).unwrap_or(&none), &none);
        out.extend(marked_source_messages(text, markers, &helpers, &consts));
    }
    out
}

/// The `&str` constants a file can name, from the constants it declares (`own`), those the files
/// of its crate declare (`in_crate`) and those every scanned crate declares (`everywhere`): a name
/// the file declares has the file's own text only, a name its crate declares has every text the
/// crate's files give it, and any other name has every text the scanned crates give it.
fn scoped_consts<'a>(
    own: &[(String, String)],
    in_crate: &'a std::collections::BTreeMap<String, Vec<String>>,
    everywhere: &std::collections::BTreeMap<String, Vec<String>>,
) -> std::borrow::Cow<'a, std::collections::BTreeMap<String, Vec<String>>> {
    let elsewhere = everywhere.keys().any(|name| !in_crate.contains_key(name));
    let own_differs = own.iter().any(|(name, _)| {
        let mine: Vec<&String> = own.iter().filter(|(n, _)| n == name).map(|(_, v)| v).collect();
        in_crate.get(name).is_none_or(|values| values.iter().collect::<Vec<_>>() != mine)
    });
    if !elsewhere && !own_differs {
        return std::borrow::Cow::Borrowed(in_crate);
    }
    let mut consts = everywhere.clone();
    for (name, values) in in_crate {
        consts.insert(name.clone(), values.clone());
    }
    for (name, _) in own {
        consts.remove(name);
    }
    for (name, value) in own {
        consts.entry(name.clone()).or_default().push(value.clone());
    }
    std::borrow::Cow::Owned(consts)
}

/// The `&str` constants `code` declares outside its comments (`const NAME: &str = "…";`, or a raw
/// `r#"…"#` value), with their text as [`leading_text`] reads it.
fn str_consts(code: &str) -> Vec<(String, String)> {
    let code = &without_comments(code);
    code.match_indices("const ")
        .filter(|&(at, _)| !code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        .filter_map(|(at, m)| {
            let rest = &code[at + m.len()..];
            let (name, rest) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?);
            let rest = rest.trim_start().strip_prefix(':')?.trim_start();
            let rest = rest.strip_prefix("&'static str").or_else(|| rest.strip_prefix("&str"))?.trim_start();
            let value = leading_text(rest.strip_prefix('=')?.trim_start())?;
            Some((name.to_string(), value))
        })
        .collect()
}

/// The text of the constant that `rest` starts with, by name or by path (`TIME_BUDGET`,
/// `crate::runtime::SELECTION_TOO_LARGE.into()`), when `consts` holds it: every text, when crates
/// declare constants of that name with different texts.
fn named_const<'a>(rest: &str, consts: &'a std::collections::BTreeMap<String, Vec<String>>) -> &'a [String] {
    let path = &rest[..rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != ':').unwrap_or(rest.len())];
    let after = &rest[path.len()..];
    let used = [")", ",", ".into()", ".to_string()", ".to_owned()"].iter().any(|end| after.starts_with(end));
    let name = path.rsplit("::").next().unwrap_or("");
    let upper = name.starts_with(|c: char| c.is_ascii_uppercase()) && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if used && upper { consts.get(name).map_or(&[], Vec::as_slice) } else { &[] }
}

/// The message literals in `code` outside its comments, as catalog templates (see
/// [`message_literals`]): the literal after each of [`MESSAGE_MARKERS`], the message argument of an
/// error enum's variant, an enum whose name ends in `Error` or `Fail` (the first argument, as in
/// `PsError::Limit(…)`, `Error::Manifest(…)` and `CompileFail::Syntax(…)`, or the one
/// [`LATER_MESSAGE_VARIANTS`] gives; not [`NAME_VARIANTS`]),
/// the messages a `.map_err` closure returns (`.map_err(|e| format!("…: {e}"))`, see
/// [`closure_returns`]) or the handler a `.map_err(name)` names returns (see [`handler_returns`]),
/// the values of a local that a `.status(name)` shows (see [`status_locals`]),
/// and the message argument of each call in `helpers` (a call and the number of arguments before
/// its message), a literal (raw ones included), the text of one of [`TEMPLATE_CALLS`] or the name of one of
/// `consts` (see [`str_consts`]), each one with or without a `&` before it. A key's name alone (`` `tint` ``)
/// is not a message. The text of a template call and an `#[error(…)]` string are format strings (see
/// [`as_template`]); in any other literal or constant every brace is literal (see
/// [`as_literal_key`]). A marker, variant, `.map_err` or helper call inside a string or character
/// literal is text and gives no message (see [`literal_spans`]).
fn source_messages(code: &str, helpers: &[(&str, usize)], consts: &std::collections::BTreeMap<String, Vec<String>>) -> Vec<String> {
    marked_source_messages(code, MESSAGE_MARKERS, helpers, consts)
}

/// [`source_messages`] with `markers` in place of [`MESSAGE_MARKERS`]. Without `Err(` among them,
/// the messages of error variants and of `.map_err` are left out as well.
fn marked_source_messages(
    code: &str,
    markers: &[&'static str],
    helpers: &[(&str, usize)],
    consts: &std::collections::BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let code = &without_comments(code);
    let spans = &literal_spans(code);
    // Whether `code[at]` is inside a string or character literal, where a call is text, not code.
    let in_literal = move |at: usize| {
        let k = spans.partition_point(|&(start, _)| start <= at);
        k > 0 && at < spans[k - 1].1
    };
    let code_matches = move |pat: &'static str| code.match_indices(pat).filter(move |&(at, _)| !in_literal(at));
    let after_markers = markers.iter().flat_map(|marker| code_matches(marker).map(|(at, _)| (&code[at + marker.len()..], *marker == "#[error(")));
    let in_variants = ["Error::", "Fail::"].into_iter().flat_map(code_matches).filter_map(|(at, m)| {
        let rest = &code[at + m.len()..];
        let (variant, args) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len()));
        let named = variant.starts_with(|c: char| c.is_ascii_uppercase()) && !NAME_VARIANTS.contains(&variant);
        let before = LATER_MESSAGE_VARIANTS.iter().find(|(v, _)| *v == variant).map_or(0, |&(_, n)| n);
        if named { skip_args(args.strip_prefix('(')?, before).map(|rest| (rest, false)) } else { None }
    });
    let in_map_err = code_matches(".map_err(").flat_map(|(at, m)| {
        let rest = code[at + m.len()..].trim_start();
        let params = rest.strip_prefix("move").map_or(rest, str::trim_start).strip_prefix('|');
        params.and_then(|p| p.find('|').map(|end| &p[end + 1..])).map(closure_returns).unwrap_or_default()
    });
    let mut handlers = vec![];
    for (at, m) in code_matches(".map_err(") {
        let rest = &code[at + m.len()..];
        let name = &rest[..rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len())];
        if name.starts_with(|c: char| c.is_ascii_lowercase()) && rest[name.len()..].starts_with(')') && !handlers.contains(&name) {
            handlers.push(name);
        }
    }
    let in_handlers = handlers.into_iter().flat_map(|name| handler_returns(code, name));
    let in_status_locals = status_locals(code).into_iter().map(|rest| (rest, false));
    let in_helpers = helpers.iter().flat_map(|&(call, before)| {
        code.match_indices(call)
            .filter(move |&(at, _)| !in_literal(at))
            .filter(|&(at, _)| call.starts_with('.') || !code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.'))
            .filter(|&(at, _)| {
                let owner = code[..at].strip_suffix("::").map(|p| p.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or(""));
                !owner.is_some_and(|o| o.starts_with(|c: char| c.is_ascii_uppercase()))
            })
            // A helper that ends in `format!(`, and an `error(` helper that is an `#[error(…)]` attribute, take a format string.
            .filter_map(move |(at, _)| {
                skip_args(&code[at + call.len()..], before).map(|rest| (rest, call.ends_with("format!(") || code[..at].ends_with("#[")))
            })
    });
    let mut out = vec![];
    let in_map_err = in_map_err.map(|rest| (rest, false));
    let in_handlers = in_handlers.map(|rest| (rest, false));
    let in_errors = in_variants.chain(in_map_err).chain(in_handlers).filter(|_| markers.contains(&"Err("));
    for (rest, takes_format) in after_markers.chain(in_errors).chain(in_status_locals).chain(in_helpers) {
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('&').map_or(rest, str::trim_start);
        let formatted = TEMPLATE_CALLS.iter().find_map(|call| rest.strip_prefix(call)).map(str::trim_start);
        let format = takes_format || formatted.is_some();
        let rest = formatted.unwrap_or(rest);
        let lits = match leading_text(rest) {
            Some(lit) => vec![lit],
            None => named_const(rest, consts).to_vec(),
        };
        for lit in lits {
            let has_word = lit.as_bytes().windows(3).any(|w| w.iter().all(u8::is_ascii_lowercase));
            let key_name = lit.len() > 1 && lit.starts_with('`') && lit.ends_with('`') && !lit.contains(' ');
            if has_word && !key_name && !NOT_MESSAGES.contains(&lit.as_str()) {
                out.push(if format { as_template(&lit) } else { as_literal_key(&lit) });
            }
        }
    }
    out
}

/// The arguments of a call whose opening parenthesis was just read, past the first `n` of them;
/// `None` when `n` is 1 or more and the call has `n` arguments or fewer. A comma or bracket inside a
/// string literal, raw ones included, or a character literal does not count (see [`top_level`]).
fn skip_args(args: &str, n: usize) -> Option<&str> {
    if n == 0 {
        return Some(args);
    }
    let comma = *top_level(args).0.get(n - 1)?;
    Some(&args[comma + 1..])
}

/// Where each value the error handler `name` of a `.map_err(name)` in `code` can return starts:
/// the closure the file binds to that name (`let fail = |e| format!("…: {e}");`, up to its `;`)
/// or the body of the function of that name (`fn unreadable(e: …) -> String { … }`), read as
/// [`closure_returns`] reads a closure.
fn handler_returns<'a>(code: &'a str, name: &str) -> Vec<&'a str> {
    let (bound, declared) = (format!("let {name} = "), format!("fn {name}("));
    let mut out = vec![];
    for (at, m) in code.match_indices(bound.as_str()).chain(code.match_indices(declared.as_str())) {
        if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &code[at + m.len()..];
        if m == bound {
            let rest = rest.strip_prefix("move").map_or(rest, str::trim_start);
            if let Some(body) = rest.strip_prefix('|').and_then(|p| p.find('|').map(|end| &p[end + 1..])) {
                out.extend(closure_returns(statement(body)));
            }
        } else if let Some(open) = rest.find('{') {
            out.extend(closure_returns(&rest[open + 1..]));
        }
    }
    out
}

/// Where each value of a local that a `.status(name)` or `.status_first(name)` in `code` shows can start: the statement of
/// the nearest `let name = ` before that call in the same function whose block is still open at
/// the call (`let line = format!("…");`, `let line = match place { … };`, up to its `;`), read as
/// [`closure_returns`] reads a closure. A `let` in a block that a `}` closes before the call is
/// skipped; a brace inside a string or character literal ([`quoted_end`]) does not open or close a
/// block. `code` comes from [`source_messages`] with its comments removed ([`without_comments`]), so
/// a brace in a comment is not seen. A local that no `.status(name)` shows is not read.
fn status_locals(code: &str) -> Vec<&str> {
    let mut out = vec![];
    for (at, m) in code.match_indices(".status(").chain(code.match_indices(".status_first(")) {
        let rest = &code[at + m.len()..];
        let name = &rest[..rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len())];
        if !name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') || !rest[name.len()..].starts_with(')') {
            continue;
        }
        let bound = format!("let {name} = ");
        let open_at_call = |b: usize| {
            let (mut depth, mut i) = (0usize, b);
            while let Some(c) = code.get(i..at).and_then(|s| s.chars().next()) {
                if let Some(end) = (c == '"' || c == '\'').then(|| quoted_end(code, i)).flatten() {
                    i = end;
                    continue;
                }
                match c {
                    '{' => depth += 1,
                    '}' => match depth.checked_sub(1) {
                        Some(d) => depth = d,
                        None => return false,
                    },
                    _ => {}
                }
                i += c.len_utf8();
            }
            true
        };
        let nearest = code[..at]
            .rmatch_indices(bound.as_str())
            .find(|&(b, _)| !code[..b].ends_with(|c: char| c.is_alphanumeric() || c == '_') && open_at_call(b));
        if let Some((b, _)) = nearest
            && !declares_fn(&code[b..at])
        {
            out.extend(closure_returns(statement(&code[b + bound.len()..])));
        }
    }
    out
}

/// Whether `code` holds the keyword `fn ` outside its string and character literals
/// ([`quoted_end`]).
fn declares_fn(code: &str) -> bool {
    let mut i = 0;
    while let Some(c) = code[i..].chars().next() {
        if let Some(end) = (c == '"' || c == '\'').then(|| quoted_end(code, i)).flatten() {
            i = end;
            continue;
        }
        if code[i..].starts_with("fn ") && !code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            return true;
        }
        i += c.len_utf8();
    }
    false
}

/// The statement `code` starts with, up to its `;` or the bracket that closes the block it is in;
/// a `;` or bracket inside a string literal, raw ones included, or a character literal does not
/// end it (see [`top_level`]).
fn statement(code: &str) -> &str {
    &code[..top_level(code).1]
}

/// Where each value a closure can return starts, `body` being the text after its parameters: the
/// body itself, each block or `if`/`else` branch in it (`{ ACB_CUT_SHORT.into() }`, not the
/// `{` of a `json!({…})` value), each `match` arm (`=>`), each statement after a `;` or after a
/// block statement's `}` (the last expression of a block or a function body) and the value of
/// each `return`, up to the bracket that closes the call the closure is given to or the function.
/// The blocks, arms and statements inside a `let` statement give a local its value, so they count
/// only when the local's name is used, outside a string literal and a `format!`, in a value the closure returns
/// (`let why = if … { format!("…") } else { … }; Error(why)`), and not when the local only goes
/// elsewhere (`let level = if … { "warning" } else { "error" }; log(level);`). A `return` counts
/// wherever it is, except inside a closure the body holds (`unwrap_or_else(|| return …)`). A
/// character literal (`'"'`, `'{'`) is skipped, so it does not open a string or a block.
fn closure_returns(body: &str) -> Vec<&str> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    // The name a `let` statement starting at `at` binds (empty for a pattern), if it is one.
    let let_at = |at: usize| {
        let rest = body[at..].trim_start().strip_prefix("let").filter(|r| r.starts_with(char::is_whitespace))?.trim_start();
        let rest = rest.strip_prefix("mut ").map_or(rest, str::trim_start);
        Some(&rest[..rest.find(|c: char| !ident(c)).unwrap_or(rest.len())])
    };
    // Each place a value starts, with the `let` whose local it gives a value to, if any, and
    // whether a `return` gives it.
    let mut found: Vec<(&str, Option<&str>, bool)> = vec![(body, None, false)];
    // For each open bracket, the `quiet` and `in_let` of the text around it: `quiet` names the
    // `let` that a value inside the bracket belongs to, `in_let` the `let` the statement is.
    let mut outer = vec![];
    let (mut quiet, mut in_let) = (None, let_at(0));
    // Where the innermost closure in the body that a `return` would leave ends.
    let mut inner_closure_end = 0;
    // Where the string or character literal last read ends: nothing inside one is syntax.
    let mut literal_end = 0;
    for (at, c) in body.char_indices() {
        if at < literal_end {
            continue;
        }
        match c {
            '|' if at >= inner_closure_end => {
                let before = body[..at].trim_end();
                let after_operator = before.ends_with(['(', ',', '=']) && !["==", "!=", "<=", ">="].iter().any(|op| before.ends_with(op));
                let opens = after_operator || (before.ends_with("move") && !before[..before.len() - 4].ends_with(ident));
                let params_end = if body[at + 1..].starts_with('|') { Some(at + 1) } else { body[at + 1..].find('|').map(|end| at + 1 + end) };
                if let Some(params_end) = params_end.filter(|_| opens) {
                    inner_closure_end = params_end + 1 + statement(&body[params_end + 1..]).len();
                }
            }
            '(' | '[' | '{' => {
                outer.push((quiet, in_let));
                if c == '{' && !body[..at].trim_end().ends_with('(') {
                    found.push((&body[at + 1..], quiet.or(in_let), false));
                }
                quiet = quiet.or(in_let);
                in_let = if c == '{' { let_at(at + 1) } else { None };
            }
            ')' | ']' | '}' => {
                let Some(around) = outer.pop() else { break };
                (quiet, in_let) = around;
                if c == '}' {
                    found.push((&body[at + 1..], quiet.or(in_let), false));
                    if in_let.is_none() {
                        in_let = let_at(at + 1);
                    }
                }
            }
            ';' => {
                found.push((&body[at + 1..], quiet, false));
                in_let = let_at(at + 1);
            }
            '=' if body[at + 1..].starts_with('>') => found.push((&body[at + 2..], quiet.or(in_let), false)),
            'r' if at >= inner_closure_end
                && body[at..].starts_with("return")
                && !body[..at].ends_with(ident)
                && !body[at + "return".len()..].starts_with(ident) =>
            {
                found.push((&body[at + "return".len()..], None, true));
            }
            '"' => literal_end = quoted_end(body, at).unwrap_or(body.len()),
            '\'' => literal_end = quoted_end(body, at).unwrap_or(at),
            _ => {}
        }
    }
    // The values the closure returns: each `return`, and each expression that ends its block
    // rather than a `;` (a block's start, which spans the whole block, aside).
    let returned: Vec<String> = found
        .iter()
        .filter(|&&(start, held, by_return)| {
            let tail = !start.trim_start().starts_with('{') && !start[statement(start).len()..].starts_with(';');
            held.is_none() && (by_return || tail)
        })
        .map(|(start, ..)| without_format_args(&without_strings(statement(start))))
        .collect();
    let used = |name: &str| !name.is_empty() && returned.iter().any(|value| holds_ascii_word(value, name));
    found.into_iter().filter(|&(_, held, _)| held.is_none_or(used)).map(|(start, ..)| start).collect()
}

/// `code`, its string literals already emptied, with the arguments of each `format!(…)` removed:
/// a value written into a format string is part of a message, not one of its own. A bracket in a
/// character literal (`')'`) does not end the arguments (see [`top_level`]).
fn without_format_args(code: &str) -> String {
    let (mut out, mut rest) = (String::new(), code);
    while let Some(at) = rest.find("format!(") {
        out.push_str(&rest[..at + "format!(".len()]);
        rest = &rest[at + "format!(".len()..];
        let (_, end) = top_level(rest);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// `code` with the text of its string literals removed, the quotes kept: a raw literal keeps its
/// prefix and its `#`s (`r#""#`). Character literals stay as they are.
fn without_strings(code: &str) -> String {
    let (mut out, mut i) = (String::new(), 0);
    while let Some(c) = code[i..].chars().next() {
        if c == '"' {
            let Some(end) = quoted_end(code, i) else {
                out.push('"');
                break;
            };
            let close = 1 + raw_hashes(code, i).unwrap_or(0);
            out.push('"');
            out.push_str(&code[end - close..end]);
            i = end;
        } else {
            let end = (c == '\'').then(|| quoted_end(code, i)).flatten().unwrap_or(i + c.len_utf8());
            out.push_str(&code[i..end]);
            i = end;
        }
    }
    out
}

/// Source without its inline test modules (`#[cfg(test)] mod tests {`, or a `cfg(all(test, …))` one), wherever they
/// stand in the file; declarations of test files (`#[cfg(test)] mod tests_x;`) stay.
fn without_test_modules(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, open)) = inline_test_module(rest) {
        out.push_str(&rest[..at]);
        rest = &rest[block_end(rest, open)..];
    }
    out + rest
}

/// Where the first inline test module in `text` starts, and where its `{` is.
fn inline_test_module(text: &str) -> Option<(usize, usize)> {
    for (at, m) in text.match_indices("#[cfg(") {
        // Only an attribute at the start of its line counts, not one in a comment or a literal.
        let line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..at];
        if !line.trim_start().is_empty() {
            continue;
        }
        let rest = &text[at + m.len()..];
        let Some(end) = rest.find(")]") else { continue };
        let cond: String = rest[..end].chars().filter(|c| !c.is_whitespace()).collect();
        if cond != "test" && !cond.starts_with("all(test,") {
            continue;
        }
        let Some(named) = after_attributes(&rest[end + 2..]).strip_prefix("mod ") else { continue };
        let body = named.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').trim_start();
        if body.starts_with('{') {
            return Some((at, text.len() - body.len()));
        }
    }
    None
}

/// `item` from its keyword on, past its attributes (`#[cfg(unix)]`) and its visibility (`pub`, `pub(crate)`).
fn after_attributes(item: &str) -> &str {
    let mut rest = item.trim_start();
    while let Some(attribute) = rest.strip_prefix("#[") {
        rest = attribute[top_level(attribute).1..].trim_start_matches(']').trim_start();
    }
    let Some(shown) = rest.strip_prefix("pub") else { return rest };
    let shown = shown.strip_prefix('(').and_then(|within| within.split_once(')')).map_or(shown, |(_, after)| after);
    shown.trim_start()
}

/// Where the block whose `{` is at `text[open]` ends, past the braces in its literals and comments; the end of `text`
/// when the block is not closed.
fn block_end(text: &str, open: usize) -> usize {
    let (mut depth, mut i) = (0usize, open);
    while let Some(c) = text[i..].chars().next() {
        if let Some(end) = (c == '"' || c == '\'').then(|| quoted_end(text, i)).flatten() {
            i = end;
            continue;
        }
        if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(text.len(), |n| i + n);
            continue;
        }
        if text[i..].starts_with("/*") {
            i = block_comment_end(text, i);
            continue;
        }
        i += c.len_utf8();
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return i,
            '}' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

/// The text of a string literal whose opening quote was just read, escapes resolved as Rust resolves
/// them (https://doc.rust-lang.org/reference/tokens.html#character-escapes): `\n`, `\r`, `\t`, `\0`,
/// `\\`, `\'`, `\"`, `\x` with two hex digits up to `7F`, and `\u{…}` with one to six hex digits
/// (underscores allowed after the first) naming a Unicode scalar value. A `\` at the end of a line
/// drops the line break and the whitespace that starts the next line. A literal with any other
/// escape, or one left unclosed, is `None`.
fn string_literal(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = s.chars();
    loop {
        match it.next()? {
            '"' => return Some(out),
            '\\' => match it.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                c @ ('\\' | '\'' | '"') => out.push(c),
                'x' => {
                    let (high, low) = (it.next()?.to_digit(16)?, it.next()?.to_digit(16)?);
                    out.push(char::from_u32(high * 16 + low).filter(char::is_ascii)?);
                }
                'u' => {
                    if it.next()? != '{' {
                        return None;
                    }
                    let (mut value, mut digits) = (0u32, 0);
                    loop {
                        match it.next()? {
                            '}' if digits > 0 => break,
                            '_' if digits > 0 => {}
                            c => {
                                value = value * 16 + c.to_digit(16)?;
                                digits += 1;
                                if digits > 6 {
                                    return None;
                                }
                            }
                        }
                    }
                    out.push(char::from_u32(value)?);
                }
                '\n' | '\r' => it = it.as_str().trim_start_matches([' ', '\t', '\n', '\r']).chars(),
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

/// A format string as a catalog template (see [`message_literals`]). `{{` and `}}` stay as they
/// are, the catalogs' literal braces.
fn as_template(s: &str) -> String {
    let mut out = String::new();
    let mut unnamed = 0;
    let mut rest = s;
    while let Some(a) = rest.find('{') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        if let Some(escaped) = after.strip_prefix('{') {
            out.push_str("{{");
            rest = escaped;
            continue;
        }
        let Some(b) = after.find('}') else {
            out.push_str(&rest[a..]);
            return out;
        };
        let name = after[..b].split(':').next().unwrap_or("");
        if name.is_empty() {
            unnamed += 1;
            out.push_str(&format!("{{_{unnamed}}}"));
        } else {
            out.push_str(&format!("{{{name}}}"));
        }
        rest = &after[b + 1..];
    }
    out.push_str(rest);
    out
}

/// A message that is not a format string as a catalog key: each of its braces is literal, so it is
/// written `{{` or `}}`.
fn as_literal_key(s: &str) -> String {
    s.replace('{', "{{").replace('}', "}}")
}

/// Every file type the save panel shows for a file that is not a document format has a
/// file-filter or plain row in each complete catalog. CSS and PostScript are format names and
/// stay in English.
#[test]
fn save_panel_file_types_are_in_complete_catalogs() {
    let mut missing = vec![];
    for lang in Lang::all().filter(|l| l.complete_menus()) {
        for (label, _) in crate::io::FILE_TYPES.iter().filter(|(label, _)| !["CSS", "PostScript"].contains(label)) {
            if tr_ctx_row(lang, "file-filter", label).is_none() && !has(lang, label) {
                missing.push(format!("{} {label}", lang.code()));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

/// A picker names its file types with their `file-filter` rows, so the save panel and the Tracing
/// Presets Import… picker show them in the interface language.
#[test]
fn pickers_name_file_types_in_the_interface_language() {
    let names = |lang| crate::file_asks::filters_in(lang, crate::io::FILE_TYPES).into_iter().map(|f| f.name).collect::<Vec<_>>();
    let (english, german) = (names(Lang::EN), names(lang("de")));
    for label in ["Tracing presets", "Action sets", "Composite fonts"] {
        assert!(english.iter().any(|n| n == label), "{label}");
        assert!(german.iter().any(|n| n == tr_ctx(lang("de"), "file-filter", label)), "{label}");
        assert!(!german.iter().any(|n| n == label), "{label} shown in English");
    }
    assert_eq!(crate::file_asks::filter_name(lang("de"), "Tracing presets"), "Nachzeichnervorgaben");
}

/// (context, English source) of the labels [`untranslated_report`] lists for a language without
/// their rows: the file dialogs' filter names, the status bar's timings, New Document's preset
/// name, the contributor tooltips, the gradient kind in a swatch's description, the printer mark
/// styles, the label of the 3D gizmo's light and Preflight's Screen output.
const RENDER_SITE_ROWS: &[(&str, &str)] = &[
    ("file-filter", "All readable files"),
    ("file-filter", "All placeable files"),
    ("file-filter", "Swatch libraries"),
    ("file-filter", "Flattener presets"),
    ("file-filter", "PDF presets"),
    ("file-filter", "Print presets"),
    ("file-filter", "Tracing presets"),
    ("file-filter", "Action sets"),
    ("file-filter", "Composite fonts"),
    ("file-filter", "Export presets"),
    ("file-filter", "SVG Compressed"),
    ("file-filter", "PDF-compatible .ai"),
    ("file-filter", "VectorCraft Template"),
    ("file-filter", "Templates"),
    ("file-filter", "Font Collection"),
    ("file-filter", "PNG Image"),
    ("file-filter", "ZIP Archive"),
    ("anchor", "Points:"),
    ("diagnostics", "render"),
    ("diagnostics", "ui"),
    ("", "Preset {number}"),
    ("", "PRs"),
    ("", "@{login}: {prs}, {commits}, +{added} / −{deleted} lines (Δ {delta}), +{binary_added} / −{binary_deleted} binary assets, {first} – {last}"),
    ("@plural", "{n} PR|{n} PRs"),
    ("@plural", "{n} commit|{n} commits"),
    ("gradient-kind", "Radial"),
    ("mark-style", "Japanese"),
    ("", "Roman"),
    ("lighting", "Light"),
    ("preflight-output", "Screen"),
];

/// A fetch failure before the first catalog lookup must not freeze the language out forever.
#[test]
fn catalog_membership_survives_an_early_font_failure() {
    const URL: &str = "test://catalog-initialization-gujarati";
    let served = [craft::ui::fonts::ServedFace {
        family: "Test Gujarati",
        style: "Regular",
        scripts: &["Gujr"],
        index: 0,
        url: URL,
        size: 0,
        integrity: "",
        coverage: &[],
    }];
    let before = build_catalogs(true, &[], &served);
    note_served_face(URL, false);
    let failed = build_catalogs(true, &[], &served);
    assert_eq!(failed.languages(), before.languages());
    let gu = failed.from_code("gu").expect("the catalog survives a failed font");
    note_served_face(URL, true);
    assert_eq!(failed.from_code("gu"), Some(gu));
}

#[test]
fn swedish_statuses_preserve_user_names() {
    let swedish = lang("sv");
    let title = "No document";
    assert_ne!(message(swedish, title), title);
    for status in [
        format!("Saved recovery data for {title}"),
        format!("{title}: not saved, so not closed"),
        format!("Saved to User Defined: {title}"),
        format!("Imported library {title}"),
        format!("Saved {title}"),
        format!("Ran {title}"),
        format!("no perspective grid preset called {title}"),
        format!("the preset {title} is not a grid of that type"),
        format!("Imported print presets: {title}"),
    ] {
        let shown = message(swedish, &status);
        assert_ne!(shown, status);
        assert!(shown.contains(title), "{shown}");
    }
}

#[test]
fn exported_file_counts_are_translated() {
    for code in ["sv", "de"] {
        let status = message(lang(code), "Exported 2 files");
        assert!(status.contains('2') && !status.contains("2 files"), "{code}: {status}");
    }
}

#[test]
fn a_swedish_relink_report_preserves_missing_filenames() {
    let name = "Cannot select my artwork.png";
    let status = crate::panels::links::relinked_status_missed(2, &[name]);
    let shown = message(lang("sv"), &status);
    assert_ne!(shown, status);
    assert!(shown.contains(name), "{shown}");
}

#[test]
fn swedish_file_progress_and_errors_keep_user_names() {
    let swedish = lang("sv");
    let filename = "Cannot select PathItem my artwork.js";
    for status in
        [format!("Saving {filename}"), format!("Saving recovery data for {filename}"), format!("Exporting {filename}"), format!("Placing {filename}")]
    {
        let shown = message(swedish, &status);
        assert!(shown.contains(filename), "{shown}");
    }
    let thrown = message_keeping(swedish, &format!("{filename}: "), "stop", " (thrown)");
    assert!(thrown.contains(filename) && thrown.contains("stop"), "{thrown}");

    let name = "Cannot duplicate PathItem demo.js";
    let previous = current();
    set_current(swedish);
    let thrown = msg_keeping_script_name(name, &format!("{name}: "), "stop", " (thrown)");
    let source_path = "lib is not available";
    let output_path = "out is not available";
    let before = format!("{name}: line 1, column 1 of {source_path}: ");
    let after = format!(" (thrown) (these files stay written: {output_path})");
    let included = msg_keeping_script_name(name, &before, "stop", &after);
    set_current(previous);
    assert!(thrown.starts_with(&format!("{name}: stop")) && !thrown.contains("(thrown)"), "{thrown}");
    assert!(included.starts_with(name) && included.contains(source_path) && included.contains(output_path), "{included}");

    let folder = "Cannot duplicate PathItem folder";
    let status = format!("Packaging {folder}");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(folder), "{shown}");

    let swatch = "Cannot select my blue";
    let status = format!("Swatch named {swatch} already exists");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(swatch), "{shown}");

    let status = format!("script file is not UTF-8 text: {name}");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(name), "{shown}");

    let specifier = "../lib is not available";
    let status = format!("script file read refused: {specifier}");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(specifier), "{shown}");

    let reason = "Script file does not exist";
    for language in [swedish, lang("de")] {
        let translated = message(language, reason);
        assert_ne!(translated, reason);
        assert_eq!(message(language, &format!("{reason}: {specifier}")), format!("{translated}: {specifier}"));
    }
    let denial = "Script file access denied";
    let path = "report isn't valid text";
    let translated = message(swedish, denial);
    assert_ne!(translated, denial);
    for language in [swedish, lang("de"), lang("zh-hans")] {
        let denial_with_path = format!("{denial}: {path}");
        let expected = ["path", "_1"]
            .iter()
            .find_map(|key| i18n().get(language, "@msg", &format!("{denial}: {{{key}}}")).map(|template| fmt(template, &[(key, path)])))
            .unwrap_or_else(|| format!("{}: {path}", message(language, denial)));
        assert_eq!(message(language, &denial_with_path), expected);
    }
    let isolated = "Proof \u{2068}draft\u{2069}.svg";
    let german = lang("de");
    let german_denial = i18n().get(german, "@msg", "Script file access denied: {path}").expect("the German diagnostic takes a path");
    assert_eq!(message(german, &format!("{denial}: {isolated}")), german_denial.replace("{path}", isolated));
    let arabic = lang("ar");
    let existing = i18n().get(arabic, "@msg", "Script file access denied: {_1} isn't valid text").expect("the existing diagnostic is translated");
    assert_eq!(message(arabic, &format!("{denial}: {path}")), fmt(existing, &[("_1", "report")]));

    let plugin = "Open a document before drawing a graph";
    let status = format!("Installed plug-in {plugin}");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(plugin), "{shown}");

    let font = "Proof is not available";
    let status = format!("the font {font} is not available");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(font), "{shown}");

    let preset = "Draft is not available";
    let status = format!("no preset named {preset}");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(preset), "{shown}");
}

#[test]
fn swedish_shape_errors_keep_the_schema_and_translate_the_reason() {
    let swedish = lang("sv");
    for template in ["`items` must be an array of {{id, corners?}}, not {v}", "`items` must be a list of {{id, anchors?}}, not {v}"] {
        let render = |line: &str| fmt(line, &[("v", "false")]).replace("{{", "{").replace("}}", "}");
        let status = render(template);
        let expected = render(i18n().get(swedish, "@msg", template).expect("shape error is translated"));
        assert_eq!(message(swedish, &status), expected);
    }
}

#[test]
fn swedish_print_messages_keep_the_queue_name_and_translate_the_default() {
    let swedish = lang("sv");
    let printer = "Open a document before drawing a graph";
    assert_ne!(message(swedish, printer), printer);
    for note in ["", ". The spooler replied: job 12"] {
        let status = format!("Sent “Proof” to {printer}{note}");
        let shown = message(swedish, &status);
        assert_ne!(shown, status);
        assert!(shown.contains(printer), "{shown}");
    }

    let default = "the default printer";
    let translated = message(swedish, default);
    assert_ne!(translated, default);
    let shown = message(swedish, &format!("Sent “Proof” to {default}"));
    assert!(shown.contains(&translated), "{shown}");

    let queue = printer;
    assert_ne!(message(swedish, queue), queue);
    let status = format!("The printer {queue} is no longer installed: the script's print jobs were not sent");
    let shown = message(swedish, &status);
    assert_ne!(shown, status);
    assert!(shown.contains(queue), "{shown}");
}

/// A print job's name, in progress or failed, is shown in Chinese with the document's title as it is, also a
/// title that reads like a message. The other statuses that start with "Printing" keep their own translation:
/// the job's template does not take their text for a title.
#[test]
fn chinese_print_statuses_keep_the_title_and_leave_no_english() {
    let title = "not found";
    for code in ["zh-hans", "zh-hant"] {
        let zh = lang(code);
        assert_ne!(message(zh, title), title, "{code}: the title reads like a translated message");
        for status in [
            format!("Printing {title}"),
            format!("Printing {title}…"),
            format!("Printing {title} failed: the background worker stopped"),
            format!("Printing “{title}”: pick the printer in the browser's print dialog"),
        ] {
            let shown = message(zh, &status);
            let around = shown.replacen(title, "", 1);
            assert!(shown.contains(title) && !around.contains(|c: char| c.is_ascii_alphabetic()), "{code}: {shown}");
        }
        for status in [
            "Printing from a script",
            "Printing from a script…",
            "Printing from a script failed: the background worker stopped",
            "Printing from a script failed: the background worker stopped (1 of 3 print jobs were sent)",
            "Printing from a script failed: Choose a printer before applying driver options.",
            "Printing from scripts is not available here: the script's print jobs were not sent",
        ] {
            let shown = message(zh, status);
            assert!(!shown.contains(|c: char| c.is_ascii_alphabetic()), "{code}: {shown}");
        }
        let no_printer = message(zh, "Printing to a printer is not available here: set jobOptions.file to print to a file");
        let around = no_printer.replacen("jobOptions.file", "", 1);
        assert!(no_printer.contains("jobOptions.file") && !around.contains(|c: char| c.is_ascii_alphabetic()), "{code}: {no_printer}");
    }
}

/// The failure of a save, an export or a package shows the job's name and the error each in the interface
/// language and keeps the file's name, also for an error that says "failed" itself or starts with a path.
#[test]
fn a_failed_job_translates_its_name_and_its_error() {
    let file = "Cannot select my artwork.png";
    for code in ["de", "zh-hans"] {
        let lang = lang(code);
        for job in ["Saving".to_string(), format!("Saving {file}"), format!("Exporting {file}"), format!("Packaging {file}")] {
            for error in ["the background worker stopped", "PNG encoding failed: the palette image is malformed", "/art/logo.png: not a file"] {
                let (name, reason) = (message(lang, &job), message(lang, error));
                assert!(name != job && reason != error, "{code}: {job:?} and {error:?} have rows");
                let shown = message(lang, &format!("{job} failed: {error}"));
                assert!(shown.contains(&name) && shown.contains(&reason) && !shown.contains(" failed"), "{code}: {shown}");
            }
        }
    }
}

/// A catalog without the row for a job's failure uses its row for any failure, or else the English one, and still
/// translates the job's name and the error.
#[test]
fn a_failed_job_without_its_own_row_translates_its_parts() {
    let rows = "@msg\tSaving {_1}\tSichern von {_1}\n@msg\tnot a file\tkeine Datei";
    let any = "\n@msg\t{_1} failed: {e}\t{_1} ging schief: {e}";
    for (more, want) in [("", "Sichern von a.png failed: keine Datei"), (any, "Sichern von a.png ging schief: keine Datei")] {
        let (catalog, problems) = I18n::from_owned([("de".to_string(), String::new(), format!("{rows}{more}"))], &["de"]);
        assert!(problems.is_empty(), "{problems:?}");
        let de = catalog.from_code("de").expect("German offered in the fixture");
        assert_eq!(message_in(&catalog, de, "Saving a.png failed: not a file"), want);
    }
}

/// The code that starts some errors is for a client that reads them. A message shows the reason alone, also as the
/// error of a job.
#[test]
fn a_message_leaves_out_the_code_for_a_client() {
    use vectorcraft_engine::{CHANGED_ON_DISK, EngineError, READ_ONLY_LOCATION};

    for (error, code) in
        [(EngineError::ReadOnlyLocation("/art/logo.svg: not a file".into()), READ_ONLY_LOCATION), (EngineError::ChangedOnDisk, CHANGED_ON_DISK)]
    {
        let error = error.to_string();
        let reason = error.strip_prefix(code).and_then(|reason| reason.strip_prefix(": ")).unwrap();
        for lang in ["en", "de"].map(lang) {
            assert_eq!(message(lang, &error), message(lang, reason), "{error}");
            let job = |error: &str| message(lang, &format!("Exporting logo.svg failed: {error}"));
            assert_eq!(job(&error), job(reason), "{error}");
        }
        assert_eq!(message(lang("en"), &error), reason);
    }
}

/// A job in progress on a file whose own name holds " failed: " is not shown as failed, and the name stays whole.
#[test]
fn a_job_in_progress_keeps_a_name_that_reads_like_a_failure() {
    let file = "Scan failed: not found";
    for code in ["de", "zh-hans"] {
        for job in [format!("Saving {file}"), format!("Exporting {file}"), format!("Printing {file}")] {
            let name = in_language(lang(code), || msg_job(&job));
            let line = message(lang(code), &format!("{job}…"));
            for shown in [name, line] {
                assert!(shown.contains(file), "{code}: {shown}");
            }
        }
    }
    // The browser's line for a print it was handed quotes the title.
    let status = format!("Printing “{file}”: pick the printer in the browser's print dialog");
    let shown = message(lang("zh-hans"), &status);
    assert!(shown.contains(file) && !shown.contains("pick the printer"), "{shown}");
}

/// Private-use characters in the file name of a job in progress stay in it, with and without " failed: " beside them.
#[test]
fn a_job_in_progress_keeps_the_private_use_characters_of_a_name() {
    for file in ["proof\u{F0000}.png", "proof\u{F0000} failed: \u{F0001}.png"] {
        for code in ["en", "de", "zh-hans"] {
            let job = format!("Exporting {file}");
            let name = in_language(lang(code), || msg_job(&job));
            assert!(name.contains(file) && name.contains("Exporting") == (code == "en"), "{code}: {name:?}");
        }
    }
}

#[test]
fn swedish_script_ui_errors_keep_control_names() {
    let swedish = lang("sv");
    let control = "Open a document before drawing a graph";
    for window in ["dialog", "palette"] {
        let status = format!("the {window} has no control named {control}");
        let shown = message(swedish, &status);
        assert_ne!(shown, status);
        assert!(shown.contains(control), "{shown}");
    }
    assert_eq!(message(swedish, "step"), "step");
    assert_ne!(tr(swedish, "step"), "step");
}

#[test]
fn preserved_eps_layers_warning_translates_its_reason() {
    let fr = lang("fr");
    let warning = "the file's layers weren't read (its editing data is for a 600 × 400 pt page, not the file's 100 × 100 pt page): it comes in as its page, on a layer above its layers, which come in empty";
    let shown = message(fr, warning);
    assert!(
        shown.contains("les calques du fichier n’ont pas été lus")
            && shown.contains("ses données de modification")
            && shown.contains("600 × 400")
            && shown.contains("100 × 100")
            && shown.contains("qui restent vides"),
        "{shown}"
    );
    assert_eq!(message(Lang::EN, warning), warning);
}
