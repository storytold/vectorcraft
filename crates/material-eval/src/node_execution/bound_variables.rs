use materialcraft_core::Value;
use materialcraft_nodes::GraphVariables;
use std::collections::BTreeMap;

pub(crate) struct BoundVariables<'a> {
    pub(crate) values: &'a BTreeMap<String, Value>,
    pub(crate) fixed: &'a [String],
    pub(crate) assigned_integers: &'a [String],
}

impl GraphVariables for BoundVariables<'_> {
    fn graph_values(&self) -> &BTreeMap<String, Value> {
        self.values
    }

    fn literal_inputs(&self) -> &[String] {
        self.fixed
    }

    fn assigned_integers(&self) -> &[String] {
        self.assigned_integers
    }
}
