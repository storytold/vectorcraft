//! Property paths: a property name followed by the steps to a node of its value.

use super::{RDF, Registry, XML, XmpError, is_ncname};

/// The most steps of a path. A value a packet can hold is less deep.
pub(crate) const MAX_STEPS: usize = 64;

/// A step from a node of a property's value to one of its children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// `[n]` or `[last()]`: an array item by its position from 1, -1 for the last.
    Item(i64),
    /// `[@xml:lang="…"]` or `[?xml:lang="…"]`: the first array item in the language.
    Lang(String),
    /// `[prefix:name="…"]`: the first array item that is a structure whose field has the text.
    Where { ns: String, name: String, text: String },
    /// `[?prefix:name="…"]` or `[@prefix:name="…"]`: the first array item with a qualifier of that name
    /// that has the text.
    WhereQual { ns: String, name: String, text: String },
    /// `/prefix:name`: a structure field.
    Field { ns: String, name: String },
    /// `/?prefix:name` or `/@xml:lang`: a qualifier.
    Qual { ns: String, name: String },
}

/// The estimated bytes `steps` hold. Each step has its own copy of its namespace, which can be much
/// longer than the prefix a path gives it by.
pub(crate) fn steps_bytes(steps: &[Step]) -> usize {
    let texts = |step: &Step| match step {
        Step::Item(_) => 0,
        Step::Lang(lang) => lang.len(),
        Step::Where { ns, name, text } | Step::WhereQual { ns, name, text } => ns.len() + name.len() + text.len(),
        Step::Field { ns, name } | Step::Qual { ns, name } => ns.len() + name.len(),
    };
    steps.iter().map(|step| std::mem::size_of::<Step>() + texts(step)).sum()
}

/// The most bytes of a namespace and name that one of `steps` compares with those of a field or
/// qualifier.
pub(crate) fn longest_name(steps: &[Step]) -> usize {
    let name = |step: &Step| match step {
        Step::Item(_) | Step::Lang(_) => 0,
        Step::Where { ns, name, .. } | Step::WhereQual { ns, name, .. } | Step::Field { ns, name } | Step::Qual { ns, name } => ns.len() + name.len(),
    };
    steps.iter().map(name).max().unwrap_or(0)
}

/// The property name and steps of the path `path` in the namespace `ns`: `name` or `prefix:name`,
/// then any number of steps. The property's prefix must name `ns`, and the prefix of a field, a
/// qualifier or a selector is required and must be registered.
pub(crate) fn parse_path(path: &str, ns: &str, registry: &Registry) -> Result<(String, Vec<Step>), XmpError> {
    let end = path.find(['/', '[']).unwrap_or(path.len());
    let (name, mut rest) = path.split_at(end);
    let name = local_name(name, ns, registry)?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        if steps.len() >= MAX_STEPS {
            return Err(XmpError::TooLarge);
        }
        let step;
        (step, rest) = if let Some(inner) = rest.strip_prefix('[') {
            selector(inner, registry)?
        } else {
            let named = rest.strip_prefix('/').ok_or(XmpError::BadName)?;
            let qualifier = named.strip_prefix(['?', '@']);
            let named = qualifier.unwrap_or(named);
            let (name, after) = named.split_at(named.find(['/', '[']).unwrap_or(named.len()));
            let (ns, name) = qualified_name(name, registry)?;
            let step = if qualifier.is_some() { Step::Qual { ns, name } } else { Step::Field { ns, name } };
            (checked(step)?, after)
        };
        steps.push(step);
    }
    steps.shrink_to_fit();
    Ok((name, steps))
}

/// Adds `step` to `path` as [`parse_path`] reads it, with the prefix `registry` has for its namespace.
pub(crate) fn push_step(path: &mut String, step: &Step, registry: &Registry) -> Result<(), XmpError> {
    let prefix = |ns: &str| registry.prefix_of(ns).ok_or(XmpError::NoPrefix);
    let quoted = |text: &str| format!("\"{}\"", text.replace('"', "\"\""));
    path.push_str(&match step {
        Step::Item(-1) => "[last()]".to_string(),
        Step::Item(index) => format!("[{index}]"),
        Step::Lang(lang) => format!("[?xml:lang={}]", quoted(lang)),
        Step::Where { ns, name, text } => format!("[{}:{name}={}]", prefix(ns)?, quoted(text)),
        Step::WhereQual { ns, name, text } => format!("[?{}:{name}={}]", prefix(ns)?, quoted(text)),
        Step::Field { ns, name } => format!("/{}:{name}", prefix(ns)?),
        Step::Qual { ns, name } => format!("/?{}:{name}", prefix(ns)?),
    });
    Ok(())
}

/// Where the last part of `path` starts: a name after its `/`, or a selector with its `[`.
pub(crate) fn leaf_start(path: &str) -> usize {
    let mut start = 0;
    let mut quote = None;
    for (at, b) in path.bytes().enumerate() {
        match (quote, b) {
            (Some(q), b) if q == b => quote = None,
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'/') => start = at + 1,
            (None, b'[') => start = at,
            _ => {}
        }
    }
    start
}

/// The local part of `name`, given alone or with the prefix of `ns`.
pub(crate) fn local_name(name: &str, ns: &str, registry: &Registry) -> Result<String, XmpError> {
    let local = match name.split_once(':') {
        Some((prefix, local)) if registry.uri_of(prefix) == Some(ns) => local,
        Some(_) => return Err(XmpError::BadName),
        None => name,
    };
    if is_ncname(local) { Ok(local.to_string()) } else { Err(XmpError::BadName) }
}

/// `step` when it names a field or qualifier a value can have: the RDF namespace holds none, and
/// `xml:lang`, a qualifier, is the only one in the XML namespace.
pub(crate) fn checked(step: Step) -> Result<Step, XmpError> {
    let ok = match &step {
        Step::Field { ns, .. } | Step::Where { ns, .. } => ns != RDF && ns != XML,
        Step::Qual { ns, name } | Step::WhereQual { ns, name, .. } => ns != RDF && (ns != XML || name == "lang"),
        Step::Item(_) | Step::Lang(_) => true,
    };
    if ok { Ok(step) } else { Err(XmpError::BadName) }
}

/// The namespace and local part of `prefix:name`.
fn qualified_name(name: &str, registry: &Registry) -> Result<(String, String), XmpError> {
    let (prefix, local) = name.split_once(':').ok_or(XmpError::BadName)?;
    let ns = registry.uri_of(prefix).ok_or(XmpError::BadName)?;
    if is_ncname(local) { Ok((ns.to_string(), local.to_string())) } else { Err(XmpError::BadName) }
}

/// The step the selector at the start of `inner`, after its `[`, gives, and what follows its `]`.
fn selector<'p>(inner: &'p str, registry: &Registry) -> Result<(Step, &'p str), XmpError> {
    let end = inner.find(['=', ']']).ok_or(XmpError::BadName)?;
    let (name, rest) = inner.split_at(end);
    if let Some(rest) = rest.strip_prefix(']') {
        let index = match name {
            "last()" => -1,
            n if !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()) => n.parse::<i64>().map_err(|_| XmpError::BadName)?,
            _ => return Err(XmpError::BadName),
        };
        return if index == 0 { Err(XmpError::BadName) } else { Ok((Step::Item(index), rest)) };
    }
    let (text, rest) = quoted(rest.get(1..).unwrap_or(""))?;
    let rest = rest.strip_prefix(']').ok_or(XmpError::BadName)?;
    let qualifier = name.strip_prefix(['?', '@']);
    if qualifier == Some("xml:lang") {
        return Ok((Step::Lang(text), rest));
    }
    let (ns, name) = qualified_name(qualifier.unwrap_or(name), registry)?;
    let step = if qualifier.is_some() { Step::WhereQual { ns, name, text } } else { Step::Where { ns, name, text } };
    Ok((checked(step)?, rest))
}

/// The text between the quotes `s` starts with, in which a doubled quote stands for one, and what
/// follows the closing quote.
fn quoted(s: &str) -> Result<(String, &str), XmpError> {
    let quote = s.chars().next().filter(|c| matches!(c, '"' | '\'')).ok_or(XmpError::BadName)?;
    let mut rest = s.get(1..).unwrap_or("");
    let mut text = String::new();
    loop {
        let (part, after) = rest.split_once(quote).ok_or(XmpError::BadName)?;
        text.push_str(part);
        match after.strip_prefix(quote) {
            Some(more) => {
                text.push(quote);
                rest = more;
            }
            None => return Ok((text, after)),
        }
    }
}
