//! The aliases a realm knows: names that stand for a property in another place, or for the first or
//! the `x-default` item of an array.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::{ENTRY_BYTES, Form, MAX_NAMESPACES, MAX_REGISTRY_BYTES, MAX_URI_BYTES, Registry, Step, XmpError};

/// The most aliases a realm registers, which hold at most [`MAX_REGISTRY_BYTES`] bytes together.
const MAX_ALIASES: usize = MAX_NAMESPACES;

/// What an alias stands for. The numbers are those of `XMPConst.ALIAS_TO_…`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AliasForm {
    /// The whole property.
    Simple,
    /// The first item of an array of this form.
    First(Form),
    /// The `x-default` item of a language alternative.
    Default,
}

impl AliasForm {
    pub(crate) const ALL: [(&'static str, AliasForm, u32); 5] = [
        ("ALIAS_TO_SIMPLE_PROP", AliasForm::Simple, 0),
        ("ALIAS_TO_ARRAY", AliasForm::First(Form::Bag), 0x200),
        ("ALIAS_TO_ORDERED_ARRAY", AliasForm::First(Form::Seq), 0x600),
        ("ALIAS_TO_ALT_ARRAY", AliasForm::First(Form::Alt), 0xE00),
        ("ALIAS_TO_ALT_TEXT", AliasForm::Default, 0x1E00),
    ];

    pub(crate) fn from_number(n: u32) -> Option<AliasForm> {
        AliasForm::ALL.iter().find(|(_, _, number)| *number == n).map(|(_, form, _)| *form)
    }

    pub(crate) fn number(self) -> u32 {
        AliasForm::ALL.iter().find(|(_, form, _)| *form == self).map_or(0, |(_, _, n)| *n)
    }

    /// The step from the actual property to what the alias stands for.
    pub(crate) fn step(self) -> Option<Step> {
        match self {
            AliasForm::Simple => None,
            AliasForm::First(_) => Some(Step::Item(1)),
            AliasForm::Default => Some(Step::Lang("x-default".into())),
        }
    }

    /// The form of the array that is made when the alias is set and there is none.
    pub(crate) fn array(self) -> Option<Form> {
        match self {
            AliasForm::Simple => None,
            AliasForm::First(form) => Some(form),
            AliasForm::Default => Some(Form::Alt),
        }
    }
}

/// The property an alias leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Alias {
    pub(crate) ns: String,
    pub(crate) name: String,
    pub(crate) form: AliasForm,
}

/// Why an alias is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The alias leads elsewhere already, another alias to the property has a different form, or one
    /// of the two names is at the other end of an alias.
    Conflict,
    /// The names are too long, or the realm has as many aliases as it may.
    TooMany,
}

#[derive(Debug, Default)]
pub(crate) struct Aliases {
    /// Alias by name by namespace.
    by_ns: BTreeMap<String, BTreeMap<String, Alias>>,
    len: usize,
    bytes: usize,
}

fn entry_bytes(ns: &str, name: &str, alias: &Alias) -> usize {
    2 * ENTRY_BYTES + ns.len() + name.len() + alias.ns.len() + alias.name.len()
}

impl Aliases {
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many aliases there are.
    pub(crate) fn count(&self) -> usize {
        self.len
    }

    pub(crate) fn get(&self, ns: &str, name: &str) -> Option<&Alias> {
        self.by_ns.get(ns)?.get(name)
    }

    /// Each alias with its namespace and name.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str, &Alias)> {
        self.by_ns.iter().flat_map(|(ns, names)| names.iter().map(move |(name, alias)| (ns.as_str(), name.as_str(), alias)))
    }

    /// The bytes adding the alias `name` in `ns` takes, 0 when it is there already.
    pub(crate) fn growth(&self, ns: &str, name: &str, alias: &Alias) -> Result<usize, Refused> {
        if let Some(found) = self.get(ns, name) {
            return if found == alias { Ok(0) } else { Err(Refused::Conflict) };
        }
        let itself = alias.ns == ns && alias.name == name;
        let conflicts =
            |(_, _, a): (&str, &str, &Alias)| a.ns == ns && a.name == name || a.ns == alias.ns && a.name == alias.name && a.form != alias.form;
        if itself || self.get(&alias.ns, &alias.name).is_some() || self.iter().any(conflicts) {
            return Err(Refused::Conflict);
        }
        let bytes = entry_bytes(ns, name, alias);
        if name.len().max(alias.name.len()) > MAX_URI_BYTES || self.len >= MAX_ALIASES || self.bytes + bytes > MAX_REGISTRY_BYTES {
            return Err(Refused::TooMany);
        }
        Ok(bytes)
    }

    /// Adds the alias `name` in `ns`, for which [`Aliases::growth`] gave `growth`.
    pub(crate) fn add(&mut self, ns: String, name: String, alias: Alias, growth: usize) {
        if growth != 0 {
            self.bytes += growth;
            self.len += 1;
            self.by_ns.entry(ns).or_default().insert(name, alias);
        }
    }

    /// Takes out the aliases `gone` picks, and gives the bytes they held.
    pub(crate) fn remove(&mut self, gone: impl Fn(&str, &str, &Alias) -> bool) -> usize {
        let mut freed = 0;
        let mut taken = 0;
        self.by_ns.retain(|ns, names| {
            names.retain(|name, alias| {
                let gone = gone(ns, name, alias);
                if gone {
                    freed += entry_bytes(ns, name, alias);
                    taken += 1;
                }
                !gone
            });
            !names.is_empty()
        });
        self.bytes -= freed;
        self.len -= taken;
        freed
    }

    /// One line for each alias: `alias => actual (form)`.
    pub(crate) fn dump(&self, registry: &Registry) -> Result<String, XmpError> {
        let mut out = String::new();
        for (ns, name, alias) in self.iter() {
            let prefix = registry.prefix_of(ns).ok_or(XmpError::NoPrefix)?;
            let actual = registry.prefix_of(&alias.ns).ok_or(XmpError::NoPrefix)?;
            let form = match alias.form {
                AliasForm::Simple => "property",
                AliasForm::First(Form::Bag) => "first item of an unordered array",
                AliasForm::First(Form::Seq) => "first item of an ordered array",
                AliasForm::First(Form::Alt) => "first item of an alternative array",
                AliasForm::Default => "x-default item of a language alternative",
            };
            // Writing to a string does not fail.
            let _ = writeln!(out, "{prefix}:{name} => {actual}:{} ({form})", alias.name);
        }
        Ok(out)
    }
}
