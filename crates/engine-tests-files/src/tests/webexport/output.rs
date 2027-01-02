//! `outputSettings`: how the page is written, the names and the folder of the files beside it, and its background.

use super::*;

/// The files of an HTML export with the output settings `o`.
fn page_files(s: &mut Session, o: Value) -> Vec<(String, Vec<u8>)> {
    files(&run(s, "document.exportForWeb", json!({"output": "html", "outputSettings": o})))
}

fn names(files: &[(String, Vec<u8>)]) -> Vec<&str> {
    files.iter().map(|(name, _)| name.as_str()).collect()
}

/// The page of an HTML export with the output settings `o`.
fn page(s: &mut Session, o: Value) -> String {
    let files = page_files(s, o);
    assert_eq!(files[0].0, "Untitled-1.html");
    String::from_utf8(files[0].1.clone()).unwrap()
}

/// [`two_colours`] with its left half a slice with the options `o`; the right half is an auto slice.
fn sliced(o: Value) -> Session {
    let mut s = two_colours();
    run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 20, "height": 30}));
    run(&mut s, "object.slice.options", o);
    s
}

fn refused(s: &mut Session, o: Value) -> String {
    s.execute("document.exportForWeb", &json!({"output": "html", "outputSettings": o})).unwrap_err().to_string()
}

#[test]
fn the_defaults_write_a_plain_page() {
    let expected = r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<title>Untitled-1</title>
<style>
body { margin: 0; }
.slices { position: relative; width: 40px; height: 30px; }
.slices > * { position: absolute; display: block; overflow: hidden; }
.slices img { display: block; border: 0; }
</style>
</head>
<body>
<div class="slices" id="Untitled-1">
<div style="left: 0px; top: 0px; width: 40px; height: 30px;"><img src="images/Untitled-1.gif" width="40" height="30" alt=""></div>
</div>
</body>
</html>
"#;
    assert_eq!(page(&mut two_colours(), json!({})), expected);
}

#[test]
fn tags_attributes_and_quotes_follow_their_settings() {
    let mut s = sliced(json!({"url": "https://example.com/", "alt": "Red half", "target": "_blank"}));
    let html = page(&mut s, json!({"tagCase": "upper", "attributeCase": "upper", "alwaysQuote": false, "alwaysAlt": false}));
    // A value HTML cannot read without quotes keeps them.
    assert!(html.contains("<A HREF=\"https://example.com/\" TARGET=_blank STYLE=\"left: 0px;"), "{html}");
    assert!(html.contains("WIDTH=20 HEIGHT=30 ALT=\"Red half\"></A>"), "{html}");
    // Without Always Add Alt only the slice with a text of its own has one.
    assert_eq!((html.matches("<IMG ").count(), html.matches(" ALT=").count()), (2, 1), "{html}");
    assert!(html.contains("<META CHARSET=utf-8>") && html.ends_with("</BODY>\n</HTML>\n"), "{html}");
    let html = page(&mut s, json!({"tagCase": "upper"}));
    assert!(html.contains("<IMG src=\"images/") && html.contains(" alt=\"\"></DIV>"), "{html}");
}

/// XHTML is lowercase and quoted with every tag closed and every image with an `alt`, whatever the other settings say.
#[test]
fn xhtml_overrides_the_settings_it_does_not_allow() {
    let mut s = sliced(json!({"kind": "noImage", "text": "Hi"}));
    let html = page(&mut s, json!({"xhtml": true, "tagCase": "upper", "attributeCase": "upper", "alwaysQuote": false, "alwaysAlt": false}));
    assert!(html.starts_with("<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\""), "{html}");
    assert!(html.contains("<html xmlns=\"http://www.w3.org/1999/xhtml\">"), "{html}");
    assert!(html.contains("<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\" />"), "{html}");
    assert!(html.contains("<style type=\"text/css\">"), "{html}");
    assert!(html.contains("width=\"20\" height=\"30\" alt=\"\" /></div>"), "{html}");
    assert!(html.contains("<div class=\"slices\" id=\"Untitled-1\">"), "{html}");
}

/// A title XHTML does not accept as an `id` is left out of the page's block.
#[test]
fn xhtml_leaves_out_an_id_it_does_not_accept() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 40, "height": 30, "name": "2 logos"}));
    rect(&mut s, [0.0, 0.0, 20.0, 30.0], "#ff0000");
    for (xhtml, block) in [(true, "<div class=\"slices\">"), (false, "<div class=\"slices\" id=\"2 logos\">")] {
        let files = page_files(&mut s, json!({ "xhtml": xhtml }));
        let html = String::from_utf8(files[0].1.clone()).unwrap();
        assert!(html.contains(block), "{html}");
    }
}

#[test]
fn indents_line_endings_comments_and_margins_follow_their_settings() {
    let mut s = two_colours();
    for (indent, one) in [("tab", "\t"), ("spaces2", "  "), ("spaces4", "    "), ("spaces8", "        ")] {
        let html = page(&mut s, json!({ "indent": indent }));
        assert!(html.contains(&format!("\n<body>\n{one}<div class=\"slices\"")), "{html}");
        assert!(html.contains(&format!("\n{one}{one}<div style=")), "{html}");
        assert!(html.contains(&format!("\n{one}</div>\n</body>\n</html>\n")), "{html}");
    }
    let lf = page(&mut s, json!({}));
    assert_eq!(page(&mut s, json!({"lineEndings": "crlf"})), lf.replace('\n', "\r\n"));
    assert_eq!(page(&mut s, json!({"lineEndings": "cr"})), lf.replace('\n', "\r"));
    let html = page(&mut s, json!({"comments": true}));
    let at = |text: &str| html.find(text).unwrap_or_else(|| panic!("{text} in {html}"));
    assert!(at("<!-- Start of the exported image -->") < at("<img ") && at("<img ") < at("<!-- End of the exported image -->"));
    assert!(!lf.contains("<!--"));
    let html = page(&mut s, json!({"zeroMargins": false}));
    assert!(!html.contains("margin") && !html.contains("body {"), "{html}");
}

/// A slice's own text with other line endings takes the page's.
#[test]
fn a_slices_text_takes_the_pages_line_endings() {
    let mut s = sliced(json!({"kind": "noImage", "text": "a\r\nb\rc\nd"}));
    assert!(page(&mut s, json!({})).contains(">a\nb\nc\nd</div>"));
    assert!(page(&mut s, json!({"lineEndings": "crlf"})).contains(">a\r\nb\r\nc\r\nd</div>"));
}

/// The characters ISO 8859-1 has no byte for, and those browsers read another way, are references.
#[test]
fn a_western_page_writes_other_characters_as_references() {
    let mut s = sliced(json!({"kind": "noImage", "text": "caf\u{e9} \u{20ac} \u{85}"}));
    let files = page_files(&mut s, json!({"encoding": "latin1"}));
    let html = &files[0].1;
    let has = |bytes: &[u8]| html.windows(bytes.len()).any(|w| w == bytes);
    assert!(has(b"<meta charset=\"iso-8859-1\">"));
    assert!(has(b">caf\xe9 &#8364; &#133;</div>"), "{}", String::from_utf8_lossy(html));
    assert!(page(&mut s, json!({})).contains(">caf\u{e9} \u{20ac} \u{85}</div>"));
}

#[test]
fn slices_are_placed_from_the_style_sheet_by_id_or_class() {
    let mut s = sliced(json!({"kind": "noImage", "text": "Hi"}));
    for (positions, rule, attribute) in [
        ("id", "\n#slice-1 { left: 0px;", "<div id=\"slice-1\">Hi</div>"),
        ("class", "\n.slices > .slice-1 { left: 0px;", "<div class=\"slice-1\">Hi</div>"),
    ] {
        let html = page(&mut s, json!({ "positions": positions }));
        assert!(html.contains(rule) && html.contains(attribute), "{html}");
        assert!(!html.contains(" style="), "{html}");
        // The rule places the text cell as its `style` does.
        let rule = html.lines().find(|l| l.contains("slice-1 {")).unwrap();
        assert!(rule.contains("height: 30px;") && rule.contains("display: flex;"), "{rule}");
    }
}

#[test]
fn slices_without_a_name_take_the_default_name() {
    let mut s = sliced(json!({"name": "logo"}));
    assert_eq!(names(&page_files(&mut s, json!({}))), ["Untitled-1.html", "images/logo.gif", "images/Untitled-1_02.gif"]);
    let files = page_files(&mut s, json!({"sliceName": "part ###"}));
    assert_eq!(names(&files), ["Untitled-1.html", "images/logo.gif", "images/part-002.gif"]);
    let html = String::from_utf8(files[0].1.clone()).unwrap();
    assert!(html.contains("src=\"images/logo.gif\"") && html.contains("src=\"images/part-002.gif\""), "{html}");
}

/// The file name pattern names every image; names that come out the same are numbered.
#[test]
fn image_files_take_the_file_name_pattern() {
    let mut s = sliced(json!({"name": "logo"}));
    let o = json!({"sliceName": "part", "fileName": "<document>-<name>-<format>"});
    assert_eq!(names(&page_files(&mut s, o)), ["Untitled-1.html", "images/Untitled-1-logo-gif.gif", "images/Untitled-1-part-gif.gif"]);
    assert_eq!(names(&page_files(&mut s, json!({"fileName": "same"}))), ["Untitled-1.html", "images/same.gif", "images/same 2.gif"]);
    // Nothing but dots names no file.
    assert_eq!(names(&page_files(&mut s, json!({"fileName": ".."})))[1..], ["images/logo.gif", "images/Untitled-1_02.gif"]);
    // Without slices the pattern names the image beside the page; without a page it leaves the image's name alone.
    let mut s = two_colours();
    assert_eq!(names(&page_files(&mut s, json!({"fileName": "<name>-web"}))), ["Untitled-1.html", "images/Untitled-1-web.gif"]);
    let lone = run(&mut s, "document.exportForWeb", json!({"outputSettings": {"fileName": "<name>-web"}}));
    assert_eq!(names(&files(&lone)), ["Untitled-1.gif"]);
}

#[test]
fn images_go_to_the_folder_named_or_beside_the_page() {
    let mut s = two_colours();
    let dir = vectorcraft_testkit::TempDir::new("web-output-folder");
    let path = dir.join("page.html").to_string_lossy().into_owned();
    for (folder, image) in [("art #1", "art #1/page.gif"), ("", "page.gif")] {
        run(&mut s, "document.exportForWeb", json!({"path": path, "output": "html", "outputSettings": {"imagesFolder": folder}}));
        assert!(std::fs::read(dir.join(image)).unwrap().starts_with(b"GIF"));
        // A `#` in a URL starts its fragment.
        let html = std::fs::read_to_string(&path).unwrap();
        assert!(html.contains(&format!("src=\"{}\"", image.replace('#', "%23"))), "{html}");
    }
    assert!(!dir.join("images").exists());
}

/// Shown as a background, the page repeats the whole image and holds no slices.
#[test]
fn the_art_can_be_the_pages_background() {
    let mut s = sliced(json!({"name": "logo"}));
    let o = json!({"pageView": "background", "backgroundImage": "/no/such/file.png", "backgroundColor": "#112233"});
    let page = page_files(&mut s, o.clone());
    assert_eq!(names(&page), ["Untitled-1.html", "images/Untitled-1.gif"]);
    assert_eq!(pixels(&page[1].1).dimensions(), (40, 30));
    let html = String::from_utf8(page[0].1.clone()).unwrap();
    assert!(html.contains("body { margin: 0; background: #112233 url(\"images/Untitled-1.gif\"); }"), "{html}");
    assert!(!html.contains("<img") && !html.contains("slices"), "{html}");
    let count =
        |s: &mut Session, output: &str| run(s, "document.exportForWeb.preview", json!({"output": output, "outputSettings": o}))["slices"].clone();
    // Images only: there is no page to be the background of.
    assert_eq!((count(&mut s, "html"), count(&mut s, "images")), (json!(1), json!(2)));
    // At the art's size, a slice that reaches past the art does not make the image larger.
    let mut s = two_colours();
    run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 200, "height": 100}));
    let p = json!({"output": "html", "clipToArtboard": false, "outputSettings": o});
    let files = files(&run(&mut s, "document.exportForWeb", p));
    assert_eq!(pixels(&files[1].1).dimensions(), (40, 30));
}

/// A browser leaves out the spaces an address starts with, and XML is UTF-8 unless its first line says otherwise.
#[test]
fn a_page_names_a_folder_with_a_space_first_and_an_xml_encoding() {
    let mut s = two_colours();
    let html = page(&mut s, json!({"imagesFolder": " my art"}));
    assert!(html.contains("src=\"%20my art/Untitled-1.gif\""), "{html}");
    let html = page(&mut s, json!({"xhtml": true, "encoding": "latin1"}));
    assert!(html.starts_with("<?xml version=\"1.0\" encoding=\"iso-8859-1\"?>\n<!DOCTYPE html PUBLIC"), "{html}");
    assert!(page(&mut s, json!({"encoding": "latin1"})).starts_with("<!DOCTYPE html>"));
}

#[test]
fn a_background_file_is_copied_or_referred_to() {
    let mut s = two_colours();
    let dir = vectorcraft_testkit::TempDir::new("web-output-background");
    // The copy does not take the name of the image beside it.
    let file = dir.join("Untitled-1.GIF");
    std::fs::write(&file, b"GIF89a tile").unwrap();
    let file = file.to_string_lossy().into_owned();
    let files = page_files(&mut s, json!({"backgroundImage": file, "backgroundColor": "matte"}));
    assert_eq!(names(&files), ["Untitled-1.html", "images/Untitled-1.gif", "images/Untitled-1 2.gif"]);
    assert_eq!(files[2].1, b"GIF89a tile");
    let html = String::from_utf8(files[0].1.clone()).unwrap();
    assert!(html.contains("background: #ffffff url(\"images/Untitled-1%202.gif\");") && html.contains("<img "), "{html}");
    // Not copied: the page refers to a path or a URL as it is, and nothing is read.
    for (image, url) in [
        ("/no/such/a (b).png", "file:///no/such/a%20%28b%29.png"),
        ("C:\\art\\tile.png", "file:///C:/art/tile.png"),
        ("file:///C:\\art\\tile.png", "file:///C:/art/tile.png"),
        ("tiles/a.png", "tiles/a.png"),
        ("..\\tiles\\a.png", "../tiles/a.png"),
        ("https://example.com/a.png?b=1&c", "https://example.com/a.png?b=1\\26 c"),
    ] {
        let files = page_files(&mut s, json!({"backgroundImage": image, "copyBackground": false}));
        assert_eq!(files.len(), 2);
        let html = String::from_utf8(files[0].1.clone()).unwrap();
        assert!(html.contains(&format!("background: url(\"{url}\");")), "{image}: {html}");
    }
    // A backslash is a character of a Unix file name.
    #[cfg(unix)]
    assert!(page(&mut s, json!({"backgroundImage": "/art/logo\\red.png", "copyBackground": false})).contains("url(\"file:///art/logo%5Cred.png\")"));
    // A URL is never copied.
    assert_eq!(page_files(&mut s, json!({"backgroundImage": "https://example.com/tile"})).len(), 2);
}

/// A background file that cannot be read stops the export before it writes anything; one no page uses is not read.
#[test]
fn a_missing_background_file_stops_only_a_page_that_uses_it() {
    let mut s = two_colours();
    let dir = vectorcraft_testkit::TempDir::new("web-output-missing");
    let path = dir.join("page.html").to_string_lossy().into_owned();
    let o = json!({"backgroundImage": dir.join("gone.png").to_string_lossy()});
    let e = s.execute("document.exportForWeb", &json!({"path": path, "output": "html", "outputSettings": o})).unwrap_err().to_string();
    assert!(e.contains("gone.png"), "{e}");
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0);
    assert_eq!(files(&run(&mut s, "document.exportForWeb", json!({ "outputSettings": o }))).len(), 1);
}

/// One slice exported without a page beside the path given keeps the name its pattern makes; the whole image takes the
/// path itself.
#[test]
fn a_lone_slices_image_keeps_its_name_beside_the_path() {
    let dir = vectorcraft_testkit::TempDir::new("web-output-lone");
    let path = dir.join("page.gif").to_string_lossy().into_owned();
    let mut s = sliced(json!({"name": "logo"}));
    let o = json!({"imagesFolder": "", "fileName": "<name>-web"});
    run(&mut s, "document.exportForWeb", json!({"path": path, "slices": "selected", "outputSettings": o}));
    assert!(dir.join("logo-web.gif").exists() && !dir.join("page.gif").exists());
    // Also when the name is the path's own with another ending.
    let other = dir.join("logo-web.jpg").to_string_lossy().into_owned();
    run(&mut s, "document.exportForWeb", json!({"path": other, "slices": "selected", "outputSettings": o}));
    assert!(!dir.join("logo-web.jpg").exists());
    run(&mut two_colours(), "document.exportForWeb", json!({"path": path, "outputSettings": o}));
    assert!(dir.join("page.gif").exists());
}

/// An exported image never replaces the background file, copied or referred to. A copy may land on the file itself.
#[test]
fn an_export_does_not_replace_its_background_file() {
    let dir = vectorcraft_testkit::TempDir::new("web-output-replace");
    let path = dir.join("page.html").to_string_lossy().into_owned();
    let tile = dir.join("tile.gif");
    std::fs::write(&tile, b"GIF89a tile").unwrap();
    let whole = tile.to_string_lossy().into_owned();
    let url = format!("file:///{}", whole.replace('\\', "/").trim_start_matches('/'));
    let (query, fragment) = (format!("{url}?v=1"), format!("{url}#repeat"));
    for (image, copy) in [
        (whole.as_str(), true),
        (whole.as_str(), false),
        ("tile.gif", false),
        (url.as_str(), false),
        (url.as_str(), true),
        (query.as_str(), false),
        (fragment.as_str(), false),
    ] {
        let o = json!({"imagesFolder": "", "backgroundImage": image, "copyBackground": copy});
        let p = json!({"path": path, "output": "html", "outputSettings": o});
        let mut s = two_colours();
        // One slice over all the art: its image is the last file unless the background is copied.
        run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
        run(&mut s, "object.slice.options", json!({"name": "tile"}));
        let e = s.execute("document.exportForWeb", &p).unwrap_err().to_string();
        assert!(e.contains("is the background image"), "{image}, copy {copy}: {e}");
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1, "nothing is written");
    }
    let o = json!({"imagesFolder": "", "backgroundImage": whole});
    run(&mut sliced(json!({"name": "logo"})), "document.exportForWeb", json!({"path": path, "output": "html", "outputSettings": o}));
    assert_eq!(std::fs::read(&tile).unwrap(), b"GIF89a tile");
}

/// The images of slices are written beside the path, and a folder at the path is refused all the same.
#[test]
fn slices_are_not_written_for_the_path_of_a_folder() {
    let dir = vectorcraft_testkit::TempDir::new("web-output-folder");
    let folder = dir.join("site.png");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.to_string_lossy().into_owned();
    let mut s = sliced(json!({"name": "logo"}));
    let params = json!({"path": path, "format": "png24"});
    let refused = format!("{path}: {}", crate::cmd::fileio::NAMES_A_FOLDER);
    assert_eq!(s.execute("document.exportForWeb", &params).unwrap_err().to_string(), refused);
    // The dialog writes the files it gets from here itself.
    assert_eq!(s.prepare_web_export(&params).err().map(|e| e.to_string()), Some(refused));
    let found = [dir.as_path(), folder.as_path()].map(|folder| std::fs::read_dir(folder).unwrap().count());
    assert_eq!(found, [1, 0], "nothing is written");
}

/// A request confined to read roots sees no background file outside them, neither in the settings nor in a page.
#[test]
fn a_background_file_outside_the_read_roots_is_not_shown() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("web-output-roots");
    let (inside, outside) = (dir.join("in"), dir.join("clients"));
    for folder in [&inside, &outside] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("tile.gif"), b"GIF89a tile").unwrap();
    }
    let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    let mut s = two_colours();
    let path = |folder: &std::path::Path| folder.join("tile.gif").to_string_lossy().into_owned();
    let url = |folder| format!("File:///{}", path(folder).replace('\\', "/").trim_start_matches('/'));
    for (tile, shown) in
        [(path(&outside), false), (url(&outside), false), ("../clients/tile.gif".into(), false), (path(&inside), true), (url(&inside), true)]
    {
        run(&mut s, "webExport.settings", json!({"outputSettings": {"backgroundImage": tile, "copyBackground": false}}));
        let mut preset = s.last_web_settings().to_json();
        preset["name"] = json!("Tiled");
        run(&mut s, "webExport.presets.save", preset);
        let settings = confine(roots.as_ref(), || run(&mut s, "webExport.settings", json!({})));
        assert_eq!(settings["settings"]["outputSettings"]["backgroundImage"], json!(if shown { tile.as_str() } else { "" }));
        let presets = confine(roots.as_ref(), || run(&mut s, "webExport.presets.list", json!({})));
        assert_eq!(presets.to_string().contains("tile.gif"), shown, "{presets}");
        // The preferences hold both.
        let prefs = confine(roots.as_ref(), || run(&mut s, "prefs.get", json!({})));
        assert_eq!(prefs.to_string().matches("tile.gif").count(), if shown { 2 } else { 0 }, "{prefs}");
        // Copied or referred to.
        for copy in [true, false] {
            let p = json!({"preset": "Tiled", "output": "html", "outputSettings": {"copyBackground": copy}});
            match confine(roots.as_ref(), || s.execute("document.exportForWeb", &p)) {
                Ok(_) => assert!(shown, "copy {copy}"),
                Err(e) => assert!(!shown && e.to_string().contains("tile.gif") && !e.to_string().contains("clients"), "copy {copy}: {e}"),
            }
        }
        assert_eq!(s.last_web_settings().to_json()["outputSettings"]["backgroundImage"], json!(tile), "the setting stays");
    }
    // A page in a read root refers to a file beside it.
    let page = inside.join("page.html").to_string_lossy().into_owned();
    for (image, readable) in [("./tile.gif", true), ("../clients/tile.gif", false)] {
        let p = json!({"path": page, "output": "html", "outputSettings": {"backgroundImage": image, "copyBackground": false}});
        assert_eq!(confine(roots.as_ref(), || s.execute("document.exportForWeb", &p)).is_ok(), readable, "{image}");
    }
    // A file of that name in the working folder does not count.
    let working = std::env::current_dir().unwrap();
    let roots = AutomationRoots::new(&[working.as_path()], &[inside.as_path()]).unwrap();
    let p = json!({"path": page, "output": "html", "outputSettings": {"backgroundImage": "Cargo.toml", "copyBackground": false}});
    let e = confine(roots.as_ref(), || s.execute("document.exportForWeb", &p)).unwrap_err().to_string();
    assert!(e.contains("outside the read roots"), "{e}");
}

/// Each way to write a background file, with the working folder inside the read roots: whether the settings show it,
/// whether a page may name it, and that a refusal gives its file name alone.
#[test]
fn one_rule_decides_which_background_files_a_confined_request_sees() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("web-output-rule");
    for folder in ["in", "clients"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    // As the system names it: a temporary folder can be a link.
    let base = crate::cmd::findfiles::plain(std::fs::canonicalize(&*dir).unwrap()).to_string_lossy().replace('\\', "/");
    let working = std::env::current_dir().unwrap();
    let roots = AutomationRoots::new(&[dir.join("in").as_path(), working.as_path()], &[&*dir]).unwrap();
    let page = |folder: &str| Some(format!("{base}/{folder}/page.html"));
    let url = |file: &str| format!("file:///{}/{file}", base.trim_start_matches('/'));
    let mut s = two_colours();
    // (background, page, in the settings, in the page)
    for (image, path, settings, exported) in [
        (format!("{base}/in/tile.gif"), None, true, true),
        (format!("{base}/clients/tile.gif"), None, false, false),
        (format!("{base}/in/../clients/tile.gif"), None, false, false),
        (url("in/tile.gif#x"), None, true, true),
        (url("clients/tile.gif?v=1"), None, false, false),
        // Without a host, or with this computer's name, an address names a file.
        (format!("///{}/in/tile.gif", base.trim_start_matches('/')), None, true, true),
        (format!("///{}/clients/tile.gif", base.trim_start_matches('/')), None, false, false),
        (format!("//LocalHost/{}/clients/tile.gif", base.trim_start_matches('/')), None, false, false),
        // A browser finds `clients/in/tile.gif` here.
        (format!("{base}/clients//../in/tile.gif"), None, false, false),
        // Escapes: in the host, one that is not text before a `..`, and a slash that ends no name.
        (format!("//loc%61lhost/{}/clients/tile.gif", base.trim_start_matches('/')), None, false, false),
        (url("in/%FF/%2e%2e/%2e%2e/clients/tile.gif"), None, false, false),
        (format!("///{}/in/%FF/%2e%2e/%2e%2e/clients/tile.gif", base.trim_start_matches('/')), None, false, false),
        (url("in/a%2Fb/../../clients/tile.gif"), None, false, false),
        ("//C|/clients/tile.gif".into(), None, false, false),
        ("//example.com/clients/tile.gif".into(), None, true, true),
        ("file://server/clients/tile.gif".into(), None, false, false),
        // Another platform's path is not a name in the working folder.
        ("C:\\clients\\tile.gif".into(), None, false, false),
        ("file:///C:/clients/tile.gif".into(), None, false, false),
        ("https://example.com/clients/tile.gif".into(), None, true, true),
        // By form alone without a page, and from the page's folder with one, whether the folder exists or not.
        ("tiles/tile.gif".into(), None, true, true),
        ("tiles/../tile.gif".into(), None, true, true),
        ("tiles/../../clients/tile.gif".into(), None, false, false),
        ("..\\clients\\tile.gif".into(), page("in"), false, false),
        ("tiles/tile.gif".into(), page("in"), true, true),
        ("clients/tile.gif".into(), page("."), true, false),
        ("../tile.gif".into(), page("in/new"), false, true),
        ("../../clients/tile.gif".into(), page("in/new"), false, false),
    ] {
        let o = json!({"backgroundImage": image, "copyBackground": false});
        // A request keeps only a file it may see, for the person at the keyboard to export with later.
        run(&mut s, "webExport.settings", json!({"reset": true}));
        for command in ["webExport.settings", "webExport.presets.save"] {
            let p = json!({"name": "Kept", "outputSettings": o});
            let refusal = confine(roots.as_ref(), || s.execute(command, &p)).err().map(|e| e.to_string());
            assert_eq!(refusal.is_none(), settings, "{command} of {image}: {refusal:?}");
            assert!(refusal.is_none_or(|e| e.contains("outside the read roots") && !e.contains("clients")), "{command} of {image}");
        }
        assert_eq!(
            s.last_web_settings().to_json()["outputSettings"]["backgroundImage"],
            json!(if settings { image.as_str() } else { "" }),
            "{image}"
        );
        run(&mut s, "webExport.settings", json!({ "outputSettings": o }));
        let shown = confine(roots.as_ref(), || run(&mut s, "webExport.settings", json!({})));
        assert_eq!(shown["settings"]["outputSettings"]["backgroundImage"], json!(if settings { image.as_str() } else { "" }), "{image}");
        let mut p = json!({"output": "html", "outputSettings": o});
        if let Some(path) = &path {
            p["path"] = json!(path);
        }
        let reply = confine(roots.as_ref(), || s.execute("document.exportForWeb", &p)).map_err(|e| e.to_string());
        match reply {
            Ok(_) => assert!(exported, "{image} from {path:?}"),
            Err(e) => {
                assert!(!exported && e.contains("outside the read roots") && !e.contains("clients"), "{image} from {path:?}: {e}");
            }
        }
    }
}

/// A page in a linked folder names what a browser finds from the address it was written to, and beside the folder the
/// links lead to. A copied background is the one file that is read.
#[cfg(unix)]
#[test]
fn a_background_is_looked_for_from_the_address_of_a_page_in_a_linked_folder() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("web-output-link");
    for folder in ["in/site", "other/site"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::os::unix::fs::symlink(dir.join("in/site"), dir.join("other/link")).unwrap();
    std::os::unix::fs::symlink(dir.join("other/site"), dir.join("in/link")).unwrap();
    let roots = AutomationRoots::new(&[dir.join("in").as_path()], &[&*dir]).unwrap();
    let mut s = two_colours();
    for (page, image) in [
        // From `other/link/`, the address `../tile.gif` is `other/tile.gif`; through the link it would be `in/tile.gif`.
        ("other/link/page.html", "../tile.gif"),
        ("in/../other/link/page.html", "../tile.gif"),
        // The page is written to `other/site`, and opened there it finds `other/tile.gif`.
        ("in/link/page.html", "../tile.gif"),
        // The page's folder is made at `other/new`, not at `in/new`.
        ("in/link/../new/page.html", "tile.gif"),
    ] {
        let path = dir.join(page).to_string_lossy().into_owned();
        let p = json!({"path": path, "output": "html", "outputSettings": {"backgroundImage": image, "copyBackground": false}});
        let e = confine(roots.as_ref(), || s.execute("document.exportForWeb", &p)).unwrap_err().to_string();
        assert!(e.contains("outside the read roots"), "{page}: {e}");
    }
    // The export keeps the file at the address.
    std::fs::write(dir.join("other/page.gif"), b"GIF89a tile").unwrap();
    let page = dir.join("other/page.html").to_string_lossy().into_owned();
    let o = json!({"imagesFolder": "", "backgroundImage": "link/../page.gif", "copyBackground": false});
    let e = s.execute("document.exportForWeb", &json!({"path": page, "output": "html", "outputSettings": o})).unwrap_err().to_string();
    assert!(e.contains("is the background image"), "{e}");
    // A copy reads `in/page.gif`, so `other/page.gif` is only an earlier export.
    std::fs::write(dir.join("in/page.gif"), b"GIF89a copied").unwrap();
    let copied = dir.join("other/link/../page.gif").to_string_lossy().into_owned();
    let o = json!({"imagesFolder": "", "backgroundImage": copied, "copyBackground": true});
    confine(roots.as_ref(), || run(&mut s, "document.exportForWeb", json!({"path": page, "output": "html", "outputSettings": o})));
    assert_eq!(std::fs::read(dir.join("other/page 2.gif")).unwrap(), b"GIF89a copied");
}

/// A browser reads `C|` at the start of an address as a drive: the bar of a relative path is encoded.
#[test]
fn a_bar_in_a_relative_background_names_no_drive() {
    let o = json!({"backgroundImage": "C|/tile.gif", "copyBackground": false});
    let dir = vectorcraft_testkit::TempDir::new("web-output-bar");
    let path = dir.join("page.html").to_string_lossy().into_owned();
    run(&mut two_colours(), "document.exportForWeb", json!({"path": path, "output": "html", "outputSettings": o}));
    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.contains("C%7C/tile.gif"), "{html}");
}

/// A backslash is a character of a Unix file name: the files beside such a page go to the page's own folder.
#[cfg(unix)]
#[test]
fn a_backslash_in_the_pages_name_is_no_folder() {
    let dir = vectorcraft_testkit::TempDir::new("web-output-backslash");
    let path = dir.join("a\\b.html").to_string_lossy().into_owned();
    run(&mut two_colours(), "document.exportForWeb", json!({"path": path, "output": "html"}));
    assert!(dir.join("images/a\\b.gif").exists());
    // A browser reads a backslash in an address as `/`.
    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.contains("src=\"images/a%5Cb.gif\""), "{html}");
}

/// A numeric reference does not stand for its character in a script or a style sheet.
#[test]
fn a_western_page_refuses_other_characters_in_a_slices_script_or_style_sheet() {
    for (text, element) in [
        ("<STYLE>p::before { content: \"→\" }</STYLE>", "style"),
        ("<b>→</b><script>alert('→')", "script"),
        ("<script data-a=\"a>b\">const s = \"</scripture>→\";</script>", "script"),
        // Tags in a comment, an attribute or a text field are none.
        ("<!--<script x='--><script>\"→\"</script>", "script"),
        ("<p title=\"<style x='\"></p><style>/* → */</style>", "style"),
        ("<textarea><script x='</textarea><script>\"→\"</script>", "script"),
        ("<!foo <textarea>><script>\"→\"</script>", "script"),
        ("<svg><title><script>\"→\"</script></title></svg>", "script"),
        ("<script ='>\"→'\"</script>", "script"),
        // The first `</script>` ends the inner pair.
        ("<script><!--<script></script>\"→\"</script>", "script"),
        ("<svg><text><![CDATA[a < b →]]></text></svg>", "CDATA section"),
        ("<![CDATA[a > <!-- → -->]]>", "CDATA section"),
    ] {
        let mut s = sliced(json!({"kind": "noImage", "text": text}));
        let e = refused(&mut s, json!({"encoding": "latin1"}));
        assert!(e.contains(&format!("a slice's {element} has `→`")), "{e}");
        assert!(page(&mut s, json!({})).contains(text));
    }
    let mut s = sliced(json!({"kind": "noImage", "text": "<script>a</script><style>p { color: red }</style><b>→</b>"}));
    let files = page_files(&mut s, json!({"encoding": "latin1"}));
    assert!(String::from_utf8_lossy(&files[0].1).contains("<b>&#8594;</b>"));
    // An attribute's reference stands for its character.
    let mut s = sliced(json!({"kind": "noImage", "text": "<script src=\"a>→.js\"></script>"}));
    let files = page_files(&mut s, json!({"encoding": "latin1"}));
    assert!(String::from_utf8_lossy(&files[0].1).contains("<script src=\"a>&#8594;.js\"></script>"));
}

/// A script or a style sheet in a comment is none: a Western page is written with it.
#[test]
fn a_western_page_takes_other_characters_in_a_slices_comment() {
    for (text, written) in [
        ("<!-- <style>p::before { content: \"→\" }</style> --><b>→</b>", "content: \"&#8594;\" }</style> --><b>&#8594;</b></div>"),
        ("a<!--<script>'→'--!>b", "a<!--<script>'&#8594;'--!>b</div>"),
        ("<style>p { color: red }</style><!-- <![CDATA[→]]> -->", "</style><!-- <![CDATA[&#8594;]]> --></div>"),
    ] {
        let mut s = sliced(json!({"kind": "noImage", "text": text}));
        let files = page_files(&mut s, json!({"encoding": "latin1"}));
        let html = String::from_utf8_lossy(&files[0].1);
        assert!(html.contains(written), "{html}");
    }
    // These comments end before the element, or are text of another one.
    for text in ["<!--><style>→</style> -->", "<textarea><!--</textarea><style>→</style> -->", "<p title=\"<!--\"><style>→</style> --></p>"] {
        let mut s = sliced(json!({"kind": "noImage", "text": text}));
        assert!(refused(&mut s, json!({"encoding": "latin1"})).contains("a slice's style has `→`"), "{text}");
    }
}

/// A page without images is the one file of its export: it is written at the path given, whatever its extension.
#[test]
fn a_page_without_images_is_written_at_its_path() {
    let mut s = two_colours();
    run(&mut s, "object.slice.create", json!({"x": 0, "y": 0, "width": 40, "height": 30}));
    run(&mut s, "object.slice.options", json!({"kind": "noImage", "text": "Hi"}));
    let dir = vectorcraft_testkit::TempDir::new("web-output-page-only");
    let path = dir.join("index.htm").to_string_lossy().into_owned();
    let r = run(&mut s, "document.exportForWeb", json!({"path": path, "output": "html"}));
    assert_eq!(r["files"], json!([path]));
    assert!(std::fs::read_to_string(&path).unwrap().contains("Hi"));
}

/// A page and its images folder cannot share a name, in any case.
#[test]
fn the_images_folder_does_not_take_the_pages_name() {
    let dir = vectorcraft_testkit::TempDir::new("web-output-folder-name");
    let path = dir.join("page.html").to_string_lossy().into_owned();
    let p = json!({"path": path, "output": "html", "outputSettings": {"imagesFolder": "Page.HTML"}});
    let e = two_colours().execute("document.exportForWeb", &p).unwrap_err().to_string();
    assert!(e.contains("imagesFolder `Page.HTML` is the page's own name"), "{e}");
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0, "nothing is written");
}

/// A long title in a pattern does not make a name too long for a file system.
#[test]
fn a_long_pattern_name_is_cut() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 40, "height": 30, "name": "é".repeat(60)}));
    rect(&mut s, [0.0, 0.0, 20.0, 30.0], "#ff0000");
    let files = page_files(&mut s, json!({"imagesFolder": "", "fileName": "<document><document><document>"}));
    let name = &files[1].0;
    assert!(name.len() <= 255 && name.len() > 150 && name.ends_with("é.gif"), "{name}");
}

#[test]
fn bad_output_settings_are_refused() {
    let mut s = two_colours();
    for (o, says) in [
        (json!([]), "must be an object"),
        (json!({"folder": "x"}), "has no `folder`"),
        (json!({"indent": "spaces3"}), "spaces3"),
        (json!({"sliceName": "x".repeat(101)}), "sliceName: at most 100"),
        (json!({"imagesFolder": "絵".repeat(86)}), "imagesFolder: at most 255 bytes"),
        (json!({"imagesFolder": "../art"}), "imagesFolder `../art`"),
        (json!({"imagesFolder": "a/b"}), "imagesFolder `a/b`"),
        (json!({"imagesFolder": ".."}), "imagesFolder `..`"),
        (json!({"backgroundColor": "beige-ish"}), "backgroundColor `beige-ish`"),
        (json!({"backgroundImage": "/art/tile.psd"}), "backgroundImage `/art/tile.psd`"),
        // A page reads it from its own folder; a copy has no folder to read it from.
        (json!({"backgroundImage": "art/tile.png"}), "backgroundImage `art/tile.png`: give the whole path"),
        (json!({"backgroundImage": "C:tile.png"}), "give the whole path"),
    ] {
        let e = refused(&mut s, o.clone());
        assert!(e.contains(says), "{o}: {e}");
        assert!(s.execute("webExport.settings", &json!({ "outputSettings": o })).is_err(), "{o}");
    }
    assert_eq!(s.last_web_settings().to_json(), defaults(), "nothing is remembered");
}

/// Remembering some output settings keeps the others, and other settings keep them all.
#[test]
fn remembered_output_settings_change_key_by_key() {
    let mut s = two_colours();
    run(&mut s, "webExport.settings", json!({"outputSettings": {"imagesFolder": "art"}}));
    run(&mut s, "webExport.settings", json!({"outputSettings": {"comments": true}}));
    let o = run(&mut s, "webExport.settings", json!({"format": "png8"}))["settings"]["outputSettings"].clone();
    assert_eq!((&o["imagesFolder"], &o["comments"], &o["alwaysAlt"]), (&json!("art"), &json!(true), &json!(true)));
}
