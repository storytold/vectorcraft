use vectorcraft_doc::{CharStyle, Document, NodeId, NodeKind};

pub(crate) use vectorcraft_ui_egui::shortcut_sheet::*;

mod tests {
    use super::*;

    include!("../../ui-egui/src/tests/support/shortcut_sheet/tests.rs");

    /// A field with a comma, a double quote or a line break is quoted, with its double quotes
    /// doubled; other fields are written as they are, and each record ends in CRLF.
    #[test]
    fn csv_quotes_fields_with_commas_quotes_and_line_breaks() {
        let sections = [
            Section { title: "Edit".into(), rows: vec![row("Paste in Front, Place", "Ctrl+F"), row("Say \"Hi\"", "")] },
            Section { title: "Two\nLines".into(), rows: vec![row("Plain", "Ctrl+,")] },
        ];
        let text = csv(&sections, ["Group", "Command", "Shortcut"]);
        assert_eq!(
            text,
            "\u{feff}Group,Command,Shortcut\r\nEdit,\"Paste in Front, Place\",Ctrl+F\r\nEdit,\"Say \"\"Hi\"\"\",\r\n\"Two\nLines\",Plain,\"Ctrl+,\"\r\n"
        );
    }

    /// The sheet lists the rows that have a shortcut and leaves out the others, and a section with
    /// no shortcut at all has no band.
    #[test]
    fn sheet_leaves_out_rows_and_sections_without_a_shortcut() {
        let sections = [
            Section { title: "Tools".into(), rows: vec![row("Pen", "P"), row("Unbound Tool", "")] },
            Section { title: "Empty Menu".into(), rows: vec![row("Nothing", "")] },
            Section { title: "Edit".into(), rows: vec![row("Copy", "Ctrl+C")] },
        ];
        let doc = sheet_document("Keyboard Shortcuts · Custom", &sections, PageSize::Letter);
        let t = texts(&doc);
        assert_eq!(t, ["Keyboard Shortcuts · Custom", "Tools", "P", "Pen", "Edit", "Ctrl+C", "Copy"]);
    }

    /// A row with more shortcuts than a column holds goes on in the next column, under its band
    /// again, and stays on the pages.
    #[test]
    fn a_row_taller_than_a_column_goes_on_in_the_next() {
        let keys: Vec<String> = (0..150).map(|i| format!("Ctrl+F{i}")).collect();
        let sections = [Section { title: "Edit".into(), rows: vec![row("Many", &keys.join(" · ")), row("After", "Ctrl+A")] }];
        let doc = sheet_document("Sheet", &sections, PageSize::Letter);
        assert_on_pages(&doc);
        let t = texts(&doc);
        for k in &keys {
            assert_eq!(t.iter().filter(|s| *s == k).count(), 1, "{k}");
        }
        assert_eq!(t.iter().filter(|s| *s == "Many").count(), 1);
        assert!(t.iter().filter(|s| *s == "Edit").count() >= 3, "{t:?}");
        assert!(t.contains(&"After".to_string()));
    }
}
