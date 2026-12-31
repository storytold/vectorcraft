//! Preserve typed graph inputs, including unconnected inputs, when localizing graph references.
use super::xml::{child_element, child_value, children_named};
use materialcraft_core::GraphPort;
use roxmltree::Node;
use std::collections::BTreeSet;

pub(super) fn read(element: Node<'_, '_>) -> Option<Result<Vec<GraphPort>, String>> {
    let interface = child_element(element, "materialcraftInterface")?;
    Some((|| {
        let mut inputs = Vec::new();
        let mut names = BTreeSet::new();
        for port in children_named(interface, "input") {
            let identifier = child_value(port, "identifier").unwrap_or("");
            if identifier.is_empty() || !names.insert(identifier) {
                return Err("Invalid or duplicate graph input identifier".into());
            }

            let type_code = child_value(port, "type").and_then(|value| value.parse().ok()).ok_or("Invalid graph input type")?;
            inputs.push(GraphPort { identifier: identifier.into(), type_code });
        }
        Ok(inputs)
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn interface_preserves_large_input_lists_and_rejects_malformed_or_duplicate_ports() {
        let parse = |body: &str| {
            let xml = format!("<compInstance><materialcraftInterface>{body}</materialcraftInterface></compInstance>");
            let document = roxmltree::Document::parse(&xml).unwrap();
            read(document.root_element()).unwrap()
        };

        assert!(parse("<input><identifier v=\"a\"/><type v=\"bad\"/></input>").is_err());
        assert!(parse("<input><identifier v=\"a\"/><type v=\"1\"/></input>".repeat(2).as_str()).is_err());

        let mut body = String::new();
        for index in 0..4097 {
            write!(body, "<input><identifier v=\"p{index}\"/><type v=\"2\"/></input>").unwrap();
        }

        assert_eq!(parse(&body).unwrap().len(), 4097);
        body.push_str("<input><identifier v=\"extra\"/><type v=\"2\"/></input>");
        assert_eq!(parse(&body).unwrap().last().unwrap().identifier, "extra");
    }
}
