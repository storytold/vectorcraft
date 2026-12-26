//! The commands' parameter schemas ([`vectorcraft_apischema::ParamSchema`]) and the API level they
//! belong to.
//!
//! A command with a schema (`CommandSpec::schema`) has its params checked against it by
//! [`crate::Session::execute`] before it runs ([`check`]), and by the steps that run a command's
//! implementation directly ([`crate::cmd::run_checked`]): a value of the wrong type, out of range
//! or not in its list, a missing required parameter or an unknown key is refused with a parameter
//! error naming the parameter, and the command does not run, so the document and its undo history
//! stay as they were. An omitted value with a default takes it. The steps of a `command.batch` or
//! an `action.batch` are checked before the first one runs. Saved steps
//! ([`crate::Session::replay`]) keep their keys a schema doesn't name, and their values are checked.
//! The command's `params` text is the text its schema writes, and `engine.commands` lists the schema
//! of each command that has one.
//!
//! [`API_VERSION`] goes up by one whenever a schema of a built-in command changes, and
//! [`SCHEMA_HASHES`] gains a row with the new level and [`schema_hash`]: a test fails while the
//! newest row does not match the schemas. Commands that plug-ins add have no schema.

use std::sync::OnceLock;

use serde_json::Value;
use vectorcraft_apischema::{ParamError, Problem};

use crate::cmd::params::unknown;
use crate::cmd::{CommandSpec, bad, command_specs};
use crate::{EngineError, Result};

/// The API level of the commands' parameters.
pub const API_VERSION: u32 = 4;

/// [`schema_hash`] at each API level, oldest first; the last row is [`API_VERSION`]'s.
pub const SCHEMA_HASHES: &[(u32, u64)] =
    &[(1, 0x9cdb_1087_7074_855c), (2, 0x0e31_5d96_7bc9_2653), (3, 0xffe0_58a3_2f0c_aa2a), (4, 0x1be4_be72_fe16_54c4)];

/// The hash of every built-in command's schema ([`vectorcraft_apischema::hash`]).
pub fn schema_hash() -> u64 {
    vectorcraft_apischema::hash(command_specs().iter().filter_map(|c| Some((c.id, c.schema?))))
}

/// Each built-in schema that is wrong in itself, with why ([`vectorcraft_apischema::ParamSchema::definition_problem`]).
/// Worked out once, the first time a command with a schema runs.
fn definition_problems() -> &'static [(&'static str, String)] {
    static PROBLEMS: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
    PROBLEMS.get_or_init(|| command_specs().iter().filter_map(|c| Some((c.id, c.schema?.definition_problem()?))).collect())
}

/// `params` checked against the schema of `spec`: a parameter error under the command's id for the
/// first problem, or the params with the defaults of omitted values filled in (`None` when the
/// command has no schema or nothing was filled in, so `params` is used as it is). A command with no
/// schema costs one branch. `saved`: the params of a saved step, whose keys the schema doesn't name
/// pass. A schema that is wrong in itself is an internal error, and its command does not run.
pub(crate) fn check(spec: &CommandSpec, params: &Value, saved: bool) -> Result<Option<Value>> {
    let Some(schema) = spec.schema else { return Ok(None) };
    if let Some((_, why)) = definition_problems().iter().find(|(id, _)| *id == spec.id) {
        return Err(EngineError::Internal { cmd: spec.id.into(), msg: why.clone() });
    }
    let checked = if saved { schema.validate_saved(params) } else { schema.validate(params) };
    checked.map_err(|e| param_error(spec.id, &e))
}

/// The parameter error of command `id` for `e`, in the words the message catalogs translate. An
/// unknown top-level key is reported as the commands without a schema report it, with the nearest
/// key.
fn param_error(id: &str, e: &ParamError) -> EngineError {
    let path = &e.path;
    match &e.problem {
        Problem::NotAnObject { got } => bad(id, format!("the params must be an object, not {got}")),
        Problem::Unknown { keys } if !path.contains(['.', '[']) => unknown(id, path, keys),
        Problem::Unknown { keys } if keys.is_empty() => bad(id, format!("unknown parameter `{path}`; the object takes no keys")),
        Problem::Unknown { keys } => bad(id, format!("unknown parameter `{path}`; it takes: {keys}", keys = keys.join(", "))),
        Problem::Missing => bad(id, format!("missing `{path}`")),
        Problem::WrongType { expected, got } => bad(id, format!("`{path}` must be {expected}, not {got}")),
        Problem::TooDeep => bad(id, format!("`{path}` is nested too deeply")),
    }
}

#[cfg(test)]
#[path = "../../apischema/src/conformance.rs"]
mod conformance;

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_apischema::{Param, ParamSchema, Type};

    use super::conformance::{check_schema, instance_valid};
    use super::*;
    use crate::Session;

    include!("tests/support/schemas/tests.rs");

    /// Every schema is sound in itself ([`ParamSchema::definition_problem`]), so no command is
    /// refused for its schema, and no parameter or command is newer than the API level.
    #[test]
    fn schemas_are_sound_and_levels_are_known() {
        fn walk(id: &str, params: &[Param]) {
            for p in params {
                assert!(p.since >= 1 && p.since <= API_VERSION, "{id}.{}", p.name);
                if let Type::Object(inner) | Type::Array(&Type::Object(inner)) = p.ty {
                    walk(id, inner);
                }
            }
        }
        assert_eq!(definition_problems(), &[]);
        for (id, schema) in schemas() {
            assert!(schema.since >= 1 && schema.since <= API_VERSION, "{id}");
            walk(id, schema.params);
        }
    }

    /// A value nested past the limit of a sound schema is a parameter error that names it, not an
    /// internal error: a color list at the nesting limit, where a color string still passes.
    #[test]
    fn a_value_nested_too_deeply_is_a_parameter_error() {
        let levels = vectorcraft_apischema::MAX_DEPTH;
        let ty = (0..levels).fold(Type::Color, |inner, _| Type::Array(Box::leak(Box::new(inner))));
        let params: &'static [Param] = Box::leak(Box::new([Param::new("fills", ty)]));
        let schema = ParamSchema::new(params, "");
        assert_eq!(schema.definition_problem(), None);
        let wrapped = |v: Value| (0..levels).fold(v, |inner, _| Value::Array(vec![inner]));
        assert!(schema.validate(&json!({"fills": wrapped(json!("#ff0000"))})).is_ok());
        let e = schema.validate(&json!({"fills": wrapped(json!([1, 0, 0]))})).unwrap_err();
        let path = format!("fills{}", "[0]".repeat(levels));
        match param_error("view.synthetic", &e) {
            EngineError::BadParams { cmd, msg } => {
                assert_eq!(cmd, "view.synthetic");
                assert_eq!(msg, format!("`{path}` is nested too deeply"));
            }
            other => panic!("not a parameter error: {other}"),
        }
        let shown = param_error("view.synthetic", &e).to_string();
        assert!(shown.starts_with("invalid parameters for `view.synthetic`") && !shown.contains("report this bug"), "{shown}");
    }

    /// Each command's JSON schema follows the 2020-12 rules, and a validator of those rules, which
    /// shares no code with the writer, gives the same answer as the schema check. None of these
    /// schemas has a lenient parameter.
    #[test]
    fn the_listed_schemas_follow_2020_12_and_agree_with_the_check() {
        let cases: &[(&str, Value)] = &[
            ("view.capsLock", json!({})),
            ("view.capsLock", json!({"on": true})),
            ("view.capsLock", json!({"on": "yes"})),
            ("view.capsLock", json!({"on": null})),
            ("view.capsLock", json!({"of": true})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 1})),
            ("view.saved.new", json!({"center": [0.5, -2], "zoom": 0.001, "rotation": -30, "name": "A"})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 1, "name": null})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 1, "rotation": null})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 0})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": -1})),
            ("view.saved.new", json!({"center": [0], "zoom": 1})),
            ("view.saved.new", json!({"center": [0, 0, 0], "zoom": 1})),
            ("view.saved.new", json!({"center": [0, "0"], "zoom": 1})),
            ("view.saved.new", json!({"zoom": 1})),
            ("view.saved.new", json!({"center": [0, 0]})),
            ("view.saved.new", json!({"center": [0, 0], "zoom": 1, "name": 5})),
            ("view.saved.edit", json!({})),
            ("view.saved.edit", json!({"name": "A", "newName": "B"})),
            ("view.saved.edit", json!({"name": null, "delete": null})),
            ("view.saved.edit", json!({"edits": []})),
            ("view.saved.edit", json!({"edits": null})),
            ("view.saved.edit", json!({"edits": [{"name": "A", "delete": true}, {"name": "B", "newName": null}]})),
            ("view.saved.edit", json!({"edits": [{"newName": "B"}]})),
            ("view.saved.edit", json!({"edits": [{"name": "A", "delete": 1}]})),
            ("view.saved.edit", json!({"edits": [{"name": "A", "x": 1}]})),
            ("view.saved.edit", json!({"edits": {"name": "A"}})),
            ("view.saved.list", json!({})),
            ("view.saved.list", json!({"all": true})),
            ("view.transparencyGrid", json!({})),
            ("view.transparencyGrid", json!({"on": null})),
            ("view.transparencyGrid", json!({"on": false})),
            ("view.transparencyGrid", json!({"on": 1})),
            ("view.snapToGlyph.options", json!({"bounds": false, "angular": true})),
            ("view.snapToGlyph.options", json!({"bounds": null})),
            ("view.snapToPixel.options", json!({"drawing": false, "scaling": true})),
            ("view.snapToPixel.options", json!({"moving": null})),
            ("view.snapToPixel.options", json!({"moving": "off"})),
            ("view.snapToPixel.options", json!({"rotating": false})),
            ("view.capsLock", json!(null)),
            ("view.saved.new", json!(null)),
            ("view.saved.edit", json!(null)),
            ("view.saved.list", json!(null)),
            ("view.transparencyGrid", json!(null)),
            ("view.snapToGlyph.options", json!(null)),
            ("view.snapToPixel.options", json!(null)),
            ("view.capsLock", json!([])),
            ("view.saved.new", json!(5)),
            ("view.transparencyGrid", json!("on")),
            ("engine.apiReference", json!({})),
            ("engine.apiReference", json!(null)),
            ("engine.apiReference", json!({"prefix": "view."})),
            ("engine.apiReference", json!([])),
        ];
        assert_eq!(schemas().len(), 8);
        for (id, schema) in schemas() {
            let written = schema.to_json();
            check_schema(&written, id).unwrap_or_else(|e| panic!("{e}\n{written:#}"));
            assert!(cases.iter().any(|(c, _)| *c == id), "{id} has no cases");
        }
        for (id, params) in cases {
            let schema = schemas().into_iter().find(|(c, _)| c == id).unwrap().1;
            assert_eq!(schema.validate(params).is_ok(), instance_valid(&schema.to_json(), params), "{id} {params}");
        }
    }

    /// The listing gives each command with a schema an `inputSchema`, the form an MCP tool's input
    /// schema takes: the same schema with the root `type` `"object"`, and every other keyword kept,
    /// nested parameters, required names, defaults and VectorCraft's own fields included. A command
    /// with no schema lists neither.
    #[test]
    fn engine_commands_list_an_input_schema_with_an_object_root() {
        let s = Session::new();
        let listed: Vec<Value> = s.commands().iter().map(|c| serde_json::to_value(c).unwrap()).collect();
        let mut with_schema = 0;
        for c in &listed {
            let id = c["id"].as_str().unwrap();
            let Some(schema) = c.get("schema") else {
                assert!(c.get("inputSchema").is_none(), "{id}");
                continue;
            };
            with_schema += 1;
            let input = c.get("inputSchema").unwrap_or_else(|| panic!("{id} has no inputSchema"));
            assert_eq!(input["type"], "object", "{id}");
            assert_eq!(input["$schema"], vectorcraft_apischema::DIALECT, "{id}");
            check_schema(input, id).unwrap_or_else(|e| panic!("{e}\n{input:#}"));
            assert!(!instance_valid(input, &Value::Null), "{id}: the arguments are an object");
            let without_type = |v: &Value| {
                let mut v = v.clone();
                v.as_object_mut().map(|o| o.remove("type"));
                v
            };
            assert_eq!(without_type(schema), without_type(input), "{id}");
        }
        assert_eq!(with_schema, schemas().len());
        let get = |id: &str| listed.iter().find(|c| c["id"] == id).unwrap();
        // No required parameter: the schema also takes null, the input schema does not.
        let list = get("view.saved.list");
        assert_eq!(list["schema"]["type"], json!(["object", "null"]));
        assert_eq!(list["inputSchema"]["type"], "object");
        // Required parameters and their constraints are kept.
        let new_view = get("view.saved.new");
        assert_eq!(new_view["inputSchema"]["required"], json!(["center", "zoom"]));
        assert_eq!(new_view["inputSchema"]["properties"], new_view["schema"]["properties"]);
        // Nested objects in an array keep their keys.
        let edit = &get("view.saved.edit")["inputSchema"]["properties"]["edits"];
        assert!(edit.to_string().contains("newName"), "{edit}");
        assert!(get("file.new").get("inputSchema").is_none());
    }

    /// A deprecated command and a deprecated parameter keep their deprecation in the input schema.
    #[test]
    fn an_input_schema_keeps_deprecation() {
        static PARAMS: [Param; 2] = [Param::new("old", Type::Boolean).optional().deprecated(1), Param::new("on", Type::Boolean).optional()];
        let schema = ParamSchema::new(&PARAMS, "Old command.").deprecated(1).to_json();
        let input = crate::cmd::input_schema(&schema);
        check_schema(&input, "synthetic").unwrap_or_else(|e| panic!("{e}\n{input:#}"));
        assert_eq!(schema["type"], json!(["object", "null"]));
        assert_eq!(input["type"], "object");
        assert_eq!(input["deprecated"], true);
        assert_eq!(input["x-deprecatedSince"], 1);
        assert_eq!(input["properties"]["old"], schema["properties"]["old"]);
        assert_eq!(input["properties"]["old"]["deprecated"], true);
        assert_eq!(input["description"], "Old command.");
    }
}
