//! The code of an SVG filter with short names in place of its pictures' data URLs, for editing the code
//! as text.

use vectorcraft_doc::SvgFilter;

use super::{edited, filter_element, read, read_unsized, roxmltree, within_size, wrap};
use crate::dataurl::is_data_url;

/// What the name of a picture starts with, its number following it.
const NAME: &str = "picture-";

/// Filter `xml` with `picture-1`, `picture-2` and so on as the links of its images, and the data URLs they
/// stand for, in that order, as they are written. A filter of at most [`SvgFilter::MAX_XML`] bytes, or one
/// that can't be read, stays as it is, with no URLs.
pub fn without_pictures(xml: &str) -> (String, Vec<String>) {
    let named = if xml.len() > SvgFilter::MAX_XML { with_names(xml) } else { None };
    named.unwrap_or_else(|| (xml.to_string(), vec![]))
}

fn with_names(xml: &str) -> Option<(String, Vec<String>)> {
    let (wrapped, head) = wrap(xml);
    let doc = read(xml, &wrapped).ok()?;
    let (mut urls, mut edits) = (vec![], vec![]);
    for link in links(filter_element(&doc).ok()?).filter(|a| is_data_url(a.value())) {
        let at = link.range_value();
        urls.push(wrapped.get(at.clone())?.to_string());
        edits.push((at.start.checked_sub(head)?, at.end.checked_sub(head)?, format!("{NAME}{}", urls.len())));
    }
    Some((edited(xml, edits)?, urls))
}

/// Filter `code` with the data URLs `urls` in place of their names ([`without_pictures`]). An error when it
/// isn't one `<filter>` element that can be read, or would be too long with the URLs
/// ([`SvgFilter::fits`]).
pub fn with_pictures(code: &str, urls: &[String]) -> Result<String, String> {
    if urls.is_empty() {
        return Ok(code.to_string());
    }
    // The names can make the code longer than it may be without its pictures.
    if code.len() > SvgFilter::MAX_WITH_PICTURES {
        within_size(code)?;
    }
    let (wrapped, head) = wrap(code);
    let doc = read_unsized(code, &wrapped)?;
    let (mut length, mut edits) = (code.len(), vec![]);
    for link in links(filter_element(&doc)?) {
        let number = link.value().strip_prefix(NAME).and_then(|n| n.parse::<usize>().ok());
        let Some(url) = number.and_then(|n| urls.get(n.checked_sub(1)?)) else { continue };
        let at = link.range_value();
        let (Some(start), Some(end)) = (at.start.checked_sub(head), at.end.checked_sub(head)) else { continue };
        let (quote, entity) = if code.as_bytes().get(end) == Some(&b'\'') { ('\'', "&apos;") } else { ('"', "&quot;") };
        let url = url.replace(quote, entity);
        length += url.len();
        // A name can be written any number of times.
        if length > 2 * SvgFilter::MAX_WITH_PICTURES {
            break;
        }
        edits.push((start, end, url));
    }
    let whole = edited(code, edits).ok_or("give one <filter> element")?;
    within_size(&whole)?;
    Ok(whole)
}

/// The links of filter `f`'s elements, in the order they are written.
fn links<'a, 'i: 'a>(f: roxmltree::Node<'a, 'i>) -> impl Iterator<Item = roxmltree::Attribute<'a, 'i>> {
    f.descendants().filter(roxmltree::Node::is_element).flat_map(|n| n.attributes()).filter(|a| a.name() == "href")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(one: &str, two: &str) -> String {
        format!(r#"<filter id="f"><feImage href="{one}" result="a"/><feImage xlink:href="{two}"/></filter>"#)
    }

    /// The code of a filter with long pictures names them, and an edit of it gets them back: moved, left out
    /// or written twice.
    #[test]
    fn a_filters_code_names_its_long_pictures() {
        let long = format!("data:image/png;base64,{}", "A".repeat(SvgFilter::MAX_XML));
        let short = "data:image/png;name=it's&amp;mine;base64,BBBB";
        let (code, urls) = without_pictures(&filter(&long, short));
        assert_eq!(code, filter("picture-1", "picture-2"));
        assert_eq!(urls, [long.clone(), short.to_string()]);
        for (edit, whole) in [
            (code, filter(&long, short)),
            (filter("picture-2", "picture-1"), filter(short, &long)),
            (filter("picture-2", "picture-2"), filter(short, short)),
            (
                "<filter><feImage href='picture-2'/></filter>".into(),
                "<filter><feImage href='data:image/png;name=it&apos;s&amp;mine;base64,BBBB'/></filter>".into(),
            ),
            (filter("picture-0", "picture-3"), filter("picture-0", "picture-3")),
        ] {
            assert_eq!(with_pictures(&edit, &urls), Ok(whole), "{edit}");
        }
    }

    /// The names of the pictures don't count toward the length of the code.
    #[test]
    fn a_filter_at_the_limit_gets_its_pictures_back() {
        let url = "data:image/png;base64,AAAA";
        let filter = |result: usize| format!(r#"<filter id="f"><feImage href="{url}" result="{}"/></filter>"#, "r".repeat(result));
        let xml = filter(SvgFilter::MAX_XML - (filter(0).len() - url.len()));
        let (code, urls) = without_pictures(&xml);
        assert_eq!((code.len(), urls.len()), (SvgFilter::MAX_XML + "picture-1".len(), 1));
        assert!(with_pictures(&code, &urls) == Ok(xml), "the same filter");
    }

    #[test]
    fn a_short_filters_code_holds_its_pictures() {
        let xml = filter("data:image/png;base64,AAAA", "data:image/png;base64,BBBB");
        assert_eq!(without_pictures(&xml), (xml.clone(), vec![]));
        assert_eq!(with_pictures(&xml, &[]), Ok(xml));
    }

    #[test]
    fn pictures_that_make_a_filter_too_long_are_refused() {
        let urls = [format!("data:{}", "A".repeat(SvgFilter::MAX_PICTURES / 2))];
        for code in [filter("picture-1", "picture-1"), format!("<filter>{}</filter>", r#"<feImage href="picture-1"/>"#.repeat(1000))] {
            let error = with_pictures(&code, &urls).unwrap_err();
            assert!(error.contains("take at most"), "{error}");
        }
        assert!(with_pictures("<filter", &urls).unwrap_err().contains("isn't valid XML"));
    }
}
