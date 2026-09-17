//! Writing a gameplay component from a description, in whichever language the project uses.
//!
//! The same [`Spec`] — properties, functions and events — becomes a Rust file, a C++ file or
//! a graph asset, in the shape `ackee new` and the samples use, so an assistant scaffolds a
//! component the same way in all three languages and the parity rules still hold.

use serde_json::Value;

use crate::toolset::ToolError;

/// A property, function parameter or event parameter type, as a client names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ty {
    /// What a client writes: `f32`, `Vec3`, `string`, `entity`.
    pub name: &'static str,
    rust: &'static str,
    cpp: &'static str,
    /// The `TypeExpr` a graph variable uses.
    graph: &'static str,
    /// A literal of the type when the spec gives no default.
    rust_zero: &'static str,
    cpp_zero: &'static str,
    graph_zero: &'static str,
}

/// Every type a scaffolded component can use.
pub const TYPES: &[Ty] = &[
    Ty {
        name: "bool",
        rust: "bool",
        cpp: "bool",
        graph: "bool",
        rust_zero: "false",
        cpp_zero: "false",
        graph_zero: "false",
    },
    Ty {
        name: "i32",
        rust: "i32",
        cpp: "std::int32_t",
        graph: "i32",
        rust_zero: "0",
        cpp_zero: "0",
        graph_zero: "0",
    },
    Ty {
        name: "i64",
        rust: "i64",
        cpp: "std::int64_t",
        graph: "i64",
        rust_zero: "0",
        cpp_zero: "0",
        graph_zero: "0",
    },
    Ty {
        name: "u32",
        rust: "u32",
        cpp: "std::uint32_t",
        graph: "u32",
        rust_zero: "0",
        cpp_zero: "0u",
        graph_zero: "0",
    },
    Ty {
        name: "u64",
        rust: "u64",
        cpp: "std::uint64_t",
        graph: "u64",
        rust_zero: "0",
        cpp_zero: "0u",
        graph_zero: "0",
    },
    Ty {
        name: "f32",
        rust: "f32",
        cpp: "float",
        graph: "f32",
        rust_zero: "0.0",
        cpp_zero: "0.0f",
        graph_zero: "0.0",
    },
    Ty {
        name: "f64",
        rust: "f64",
        cpp: "double",
        graph: "f64",
        rust_zero: "0.0",
        cpp_zero: "0.0",
        graph_zero: "0.0",
    },
    Ty {
        name: "string",
        rust: "String",
        cpp: "std::string",
        graph: "string",
        rust_zero: "String::new()",
        cpp_zero: "{}",
        graph_zero: "\"\"",
    },
    Ty {
        name: "Vec2",
        rust: "Vec2",
        cpp: "ackee::Vec2",
        graph: "Vec2",
        rust_zero: "Vec2::ZERO",
        cpp_zero: "{}",
        graph_zero: "(0.0, 0.0)",
    },
    Ty {
        name: "Vec3",
        rust: "Vec3",
        cpp: "ackee::Vec3",
        graph: "Vec3",
        rust_zero: "Vec3::ZERO",
        cpp_zero: "{}",
        graph_zero: "(0.0, 0.0, 0.0)",
    },
    Ty {
        name: "Vec4",
        rust: "Vec4",
        cpp: "ackee::Vec4",
        graph: "Vec4",
        rust_zero: "Vec4::ZERO",
        cpp_zero: "{}",
        graph_zero: "(0.0, 0.0, 0.0, 0.0)",
    },
    Ty {
        name: "Color",
        rust: "Color",
        cpp: "ackee::Color",
        graph: "Color",
        rust_zero: "Color::WHITE",
        cpp_zero: "{}",
        graph_zero: "(1.0, 1.0, 1.0, 1.0)",
    },
    Ty {
        name: "entity",
        rust: "Entity",
        cpp: "ackee::Entity",
        graph: "entity",
        rust_zero: "Entity::NONE",
        cpp_zero: "{}",
        graph_zero: "None",
    },
];

/// The names a client may use for a type.
pub fn type_names() -> Vec<&'static str> {
    TYPES.iter().map(|ty| ty.name).collect()
}

fn type_named(name: &str) -> Result<Ty, ToolError> {
    TYPES
        .iter()
        .copied()
        .find(|ty| ty.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            ToolError::new(format!(
                "`{name}` is not a type a scaffolded component can use; they are {}",
                type_names().join(", ")
            ))
        })
}

/// One property, or one parameter of a function or event.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
    /// The default a property starts at; parameters have none.
    pub default: Option<Value>,
    pub doc: String,
}

/// A function the component offers to graphs and to other components.
#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub params: Vec<Field>,
    pub returns: Option<Ty>,
    pub doc: String,
}

/// An event the component emits.
#[derive(Debug, Clone)]
pub struct Event {
    pub name: String,
    pub params: Vec<Field>,
    pub doc: String,
}

/// What to write.
#[derive(Debug, Clone)]
pub struct Spec {
    pub name: String,
    pub doc: String,
    pub properties: Vec<Field>,
    pub functions: Vec<Function>,
    pub events: Vec<Event>,
}

/// Reads a spec from a tool's arguments, naming the first thing that is wrong.
pub fn read_spec(
    name: &str,
    doc: &str,
    properties: &[Value],
    functions: &[Value],
    events: &[Value],
) -> Result<Spec, ToolError> {
    if !is_type_name(name) {
        return Err(ToolError::new(format!(
            "`{name}` is not a component name: start with a letter and use letters, digits \
             and `_`"
        )));
    }
    Ok(Spec {
        name: name.to_string(),
        doc: doc.to_string(),
        properties: properties
            .iter()
            .map(|value| read_field(value, true))
            .collect::<Result<_, _>>()?,
        functions: functions
            .iter()
            .map(read_function)
            .collect::<Result<_, _>>()?,
        events: events.iter().map(read_event).collect::<Result<_, _>>()?,
    })
}

fn is_type_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_field_name(name: &str) -> bool {
    !name.is_empty() && is_type_name(name)
}

fn read_field(value: &Value, allow_default: bool) -> Result<Field, ToolError> {
    let object = value
        .as_object()
        .ok_or_else(|| ToolError::new("a property is an object with `name` and `type`"))?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("a property needs a `name`"))?;
    if !is_field_name(name) {
        return Err(ToolError::new(format!(
            "`{name}` is not a name: use letters, digits and `_`"
        )));
    }
    let ty = type_named(
        object
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new(format!("`{name}` needs a `type`")))?,
    )?;
    Ok(Field {
        name: name.to_string(),
        ty,
        default: allow_default
            .then(|| object.get("default").cloned())
            .flatten(),
        doc: object
            .get("doc")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

fn read_params(object: &serde_json::Map<String, Value>) -> Result<Vec<Field>, ToolError> {
    object
        .get("params")
        .and_then(Value::as_array)
        .map(|params| {
            params
                .iter()
                .map(|value| read_field(value, false))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

fn read_function(value: &Value) -> Result<Function, ToolError> {
    let object = value
        .as_object()
        .ok_or_else(|| ToolError::new("a function is an object with a `name`"))?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("a function needs a `name`"))?;
    if !is_field_name(name) {
        return Err(ToolError::new(format!("`{name}` is not a function name")));
    }
    Ok(Function {
        name: name.to_string(),
        params: read_params(object)?,
        returns: object
            .get("returns")
            .and_then(Value::as_str)
            .map(type_named)
            .transpose()?,
        doc: object
            .get("doc")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

fn read_event(value: &Value) -> Result<Event, ToolError> {
    let object = value
        .as_object()
        .ok_or_else(|| ToolError::new("an event is an object with a `name`"))?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("an event needs a `name`"))?;
    if !is_field_name(name) {
        return Err(ToolError::new(format!("`{name}` is not an event name")));
    }
    Ok(Event {
        name: name.to_string(),
        params: read_params(object)?,
        doc: object
            .get("doc")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

/// `PlayerController` becomes `player_controller`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (index, character) in name.chars().enumerate() {
        if character.is_ascii_uppercase() {
            if index > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(character.to_ascii_lowercase());
        } else {
            out.push(character);
        }
    }
    out
}

/// Doc comment lines with `prefix`, or nothing when there is no text.
fn doc_lines(text: &str, prefix: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    text.lines()
        .map(|line| format!("{prefix} {}\n", line.trim_end()))
        .collect()
}

impl Field {
    fn rust_default(&self) -> String {
        match &self.default {
            Some(value) => rust_literal(self.ty, value),
            None => self.ty.rust_zero.to_string(),
        }
    }

    fn cpp_default(&self) -> String {
        match &self.default {
            Some(value) => cpp_literal(self.ty, value),
            None => self.ty.cpp_zero.to_string(),
        }
    }

    fn graph_default(&self) -> String {
        match &self.default {
            Some(value) => graph_literal(self.ty, value),
            None => self.ty.graph_zero.to_string(),
        }
    }
}

fn numbers(value: &Value, count: usize) -> Option<Vec<f64>> {
    let values = value.as_array()?;
    (values.len() == count)
        .then(|| values.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
        .flatten()
}

fn rust_literal(ty: Ty, value: &Value) -> String {
    match ty.name {
        "bool" => value.as_bool().map(|v| v.to_string()),
        "i32" | "i64" | "u32" | "u64" => value.as_i64().map(|v| v.to_string()),
        "f32" | "f64" => value.as_f64().map(|v| format!("{v:?}")),
        "string" => value.as_str().map(|text| format!("{:?}.to_string()", text)),
        "Vec2" | "Vec3" | "Vec4" | "Color" => {
            let count = vector_len(ty.name);
            numbers(value, count).map(|values| {
                let parts: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
                format!("{}::new({})", ty.rust, parts.join(", "))
            })
        }
        _ => None,
    }
    .unwrap_or_else(|| ty.rust_zero.to_string())
}

fn cpp_literal(ty: Ty, value: &Value) -> String {
    match ty.name {
        "bool" => value.as_bool().map(|v| v.to_string()),
        "i32" | "i64" => value.as_i64().map(|v| v.to_string()),
        "u32" | "u64" => value.as_u64().map(|v| format!("{v}u")),
        "f32" => value.as_f64().map(|v| format!("{v:?}f")),
        "f64" => value.as_f64().map(|v| format!("{v:?}")),
        "string" => value.as_str().map(|text| format!("{text:?}")),
        "Vec2" | "Vec3" | "Vec4" | "Color" => numbers(value, vector_len(ty.name)).map(|values| {
            let parts: Vec<String> = values.iter().map(|v| format!("{v:?}f")).collect();
            format!("{{{}}}", parts.join(", "))
        }),
        _ => None,
    }
    .unwrap_or_else(|| ty.cpp_zero.to_string())
}

fn graph_literal(ty: Ty, value: &Value) -> String {
    match ty.name {
        "bool" => value.as_bool().map(|v| v.to_string()),
        "i32" | "i64" | "u32" | "u64" => value.as_i64().map(|v| v.to_string()),
        "f32" | "f64" => value.as_f64().map(|v| format!("{v:?}")),
        "string" => value.as_str().map(|text| format!("{text:?}")),
        "Vec2" | "Vec3" | "Vec4" | "Color" => numbers(value, vector_len(ty.name)).map(|values| {
            let parts: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
            format!("({})", parts.join(", "))
        }),
        _ => None,
    }
    .unwrap_or_else(|| ty.graph_zero.to_string())
}

fn vector_len(name: &str) -> usize {
    match name {
        "Vec2" => 2,
        "Vec3" => 3,
        _ => 4,
    }
}

/// The Rust source of the component, as its own module file.
pub fn rust(spec: &Spec) -> String {
    let mut out = String::new();
    out.push_str(&doc_lines(
        if spec.doc.is_empty() {
            "An Ackee gameplay component."
        } else {
            &spec.doc
        },
        "//!",
    ));
    out.push_str("\nuse ackee::prelude::*;\n\n");

    // The derive comes first: `#[event]` is one of its helper attributes, so it is not in
    // scope until the derive has introduced it.
    out.push_str("#[derive(Component, Debug)]\n");
    for event in &spec.events {
        let params: Vec<String> = event
            .params
            .iter()
            .map(|param| format!("{}: {}", param.name, param.ty.rust))
            .collect();
        out.push_str(&format!(
            "#[event({}({}))]\n",
            event.name,
            params.join(", ")
        ));
    }
    out.push_str("pub struct ");
    out.push_str(&spec.name);
    out.push_str(" {\n");
    for property in &spec.properties {
        out.push_str(&doc_lines(&property.doc, "    ///"));
        out.push_str(&format!(
            "    #[property]\n    pub {}: {},\n",
            property.name, property.ty.rust
        ));
    }
    out.push_str("}\n\nimpl Default for ");
    out.push_str(&spec.name);
    out.push_str(" {\n    fn default() -> Self {\n        Self {\n");
    for property in &spec.properties {
        out.push_str(&format!(
            "            {}: {},\n",
            property.name,
            property.rust_default()
        ));
    }
    out.push_str("        }\n    }\n}\n");

    if !spec.functions.is_empty() {
        out.push_str(&format!("\n#[ackee::functions]\nimpl {} {{\n", spec.name));
        for (index, function) in spec.functions.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(&doc_lines(&function.doc, "    ///"));
            let params: Vec<String> = function
                .params
                .iter()
                .map(|param| format!("{}: {}", param.name, param.ty.rust))
                .collect();
            let returns = function
                .returns
                .map(|ty| format!(" -> {}", ty.rust))
                .unwrap_or_default();
            let arguments = if params.is_empty() {
                String::new()
            } else {
                format!(", {}", params.join(", "))
            };
            out.push_str(&format!(
                "    #[function(graph)]\n    fn {}(&mut self, ctx: &mut Context<'_>{arguments}){returns} {{\n",
                function.name
            ));
            for param in &function.params {
                out.push_str(&format!("        let _ = {};\n", param.name));
            }
            out.push_str("        let _ = ctx;\n");
            match function.returns {
                Some(ty) => out.push_str(&format!("        {}\n", ty.rust_zero)),
                None => out.push_str("        // TODO: write what this does.\n"),
            }
            out.push_str("    }\n");
        }
        out.push_str("}\n");
    }

    out.push_str(&format!(
        "\nimpl Behaviour for {} {{\n    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {{\n        let _ = ctx;\n    }}\n\n    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {{\n        let (_, _) = (ctx, dt);\n    }}\n}}\n",
        spec.name
    ));
    out
}

/// The C++ source of the component.
pub fn cpp(spec: &Spec) -> String {
    let mut out = String::new();
    out.push_str(&doc_lines(
        if spec.doc.is_empty() {
            "An Ackee gameplay component."
        } else {
            &spec.doc
        },
        "//",
    ));
    out.push_str("#include <ackee/ackee.hpp>\n\n#include <cstdint>\n#include <string>\n\n");
    out.push_str(&format!(
        "class {0} : public ackee::Component {{\n    ACKEE_COMPONENT({0})\npublic:\n",
        spec.name
    ));
    for property in &spec.properties {
        out.push_str(&doc_lines(&property.doc, "    //"));
        out.push_str(&format!(
            "    ACKEE_PROPERTY({}, {}) = {};\n",
            property.ty.cpp,
            property.name,
            property.cpp_default()
        ));
    }
    for function in &spec.functions {
        out.push('\n');
        out.push_str(&doc_lines(&function.doc, "    //"));
        let params: Vec<String> = function
            .params
            .iter()
            .map(|param| format!("{} {}", param.ty.cpp, param.name))
            .collect();
        let returns = function.returns.map_or("void", |ty| ty.cpp);
        out.push_str(&format!(
            "    {returns} {}({}) {{\n",
            function.name,
            params.join(", ")
        ));
        for param in &function.params {
            out.push_str(&format!("        (void){};\n", param.name));
        }
        match function.returns {
            Some(ty) => out.push_str(&format!("        return {};\n", ty.cpp_zero)),
            None => out.push_str("        // TODO: write what this does.\n"),
        }
        out.push_str("    }\n");
    }
    out.push_str("\n    void on_begin_play() override {}\n\n    void on_tick(float) override {}\n");

    if !spec.functions.is_empty() {
        let entries: Vec<String> = spec
            .functions
            .iter()
            .map(|function| {
                let names: Vec<String> = function
                    .params
                    .iter()
                    .map(|param| format!("{:?}", param.name))
                    .collect();
                let params = if names.is_empty() {
                    String::new()
                } else {
                    format!(", ackee::params({})", names.join(", "))
                };
                format!(
                    "        ACKEE_FUNCTION({}, ackee::graph{params})",
                    function.name
                )
            })
            .collect();
        out.push_str(&format!(
            "\n    ACKEE_FUNCTIONS(\n{})\n",
            entries.join(",\n")
        ));
    }
    if !spec.events.is_empty() {
        let entries: Vec<String> = spec
            .events
            .iter()
            .map(|event| {
                let params: Vec<String> = event
                    .params
                    .iter()
                    .map(|param| format!("ackee::param<{}>({:?})", param.ty.cpp, param.name))
                    .collect();
                format!("        ACKEE_EVENT({}, {})", event.name, params.join(", "))
            })
            .collect();
        out.push_str(&format!("\n    ACKEE_EVENTS(\n{})\n", entries.join(",\n")));
    }
    out.push_str(&format!("}};\nACKEE_REGISTER({});\n", spec.name));
    out
}

/// The component as a graph asset, with a variable per property and an empty event graph.
pub fn graph(spec: &Spec) -> String {
    let mut out = String::new();
    out.push_str(&doc_lines(
        if spec.doc.is_empty() {
            "An Ackee gameplay component, written as a graph."
        } else {
            &spec.doc
        },
        "//",
    ));
    out.push_str("(\n    version: 1,\n    kind: Component,\n    variables: [\n");
    for property in &spec.properties {
        out.push_str(&format!(
            "        (name: {:?}, type: {:?}, default: Some({})),\n",
            property.name,
            property.ty.graph,
            property.graph_default()
        ));
    }
    out.push_str("    ],\n    event_graphs: [\n        (\n            name: \"EventGraph\",\n");
    out.push_str("            nodes: [\n                (id: 1, key: \"event.BeginPlay\", pos: (0.0, 0.0)),\n            ],\n");
    out.push_str("        ),\n    ],\n");

    out.push_str("    functions: [\n");
    for function in &spec.functions {
        let params: Vec<String> = function
            .params
            .iter()
            .map(|param| format!("(name: {:?}, type: {:?})", param.name, param.ty.graph))
            .collect();
        let returns = function
            .returns
            .map(|ty| format!("(name: \"result\", type: {:?})", ty.graph))
            .unwrap_or_default();
        let inputs = if params.is_empty() {
            String::new()
        } else {
            format!(", inputs: [{}]", params.join(", "))
        };
        let outputs = if returns.is_empty() {
            String::new()
        } else {
            format!(", outputs: [{returns}]")
        };
        out.push_str(&format!(
            "        (name: {:?}{inputs}{outputs}),\n",
            function.name
        ));
    }
    out.push_str("    ],\n    macros: [],\n)\n");
    out
}

#[cfg(test)]
mod tests {
    use super::{Spec, cpp, graph, read_spec, rust, snake_case};
    use serde_json::json;

    fn spec() -> Spec {
        read_spec(
            "Pickup",
            "Gives the player points and disappears.",
            &[
                json!({ "name": "points", "type": "i32", "default": 5, "doc": "What it is worth" }),
                json!({ "name": "spin", "type": "f32", "default": 90.0 }),
                json!({ "name": "label", "type": "string", "default": "coin" }),
                json!({ "name": "offset", "type": "Vec3", "default": [0.0, 1.0, 0.0] }),
            ],
            &[json!({
                "name": "collect",
                "params": [{ "name": "by", "type": "entity" }],
                "returns": "bool",
                "doc": "Collects it, once.",
            })],
            &[json!({
                "name": "collected",
                "params": [{ "name": "points", "type": "i32" }],
            })],
        )
        .expect("a spec")
    }

    #[test]
    fn writes_rust_a_module_would_accept() {
        let source = rust(&spec());
        assert!(source.contains("#[derive(Component, Debug)]"), "{source}");
        assert!(source.contains("pub struct Pickup {"), "{source}");
        assert!(
            source.contains("    #[property]\n    pub points: i32,"),
            "{source}"
        );
        assert!(source.contains("points: 5,"), "{source}");
        assert!(source.contains("spin: 90.0,"), "{source}");
        assert!(source.contains("label: \"coin\".to_string(),"), "{source}");
        assert!(
            source.contains("offset: Vec3::new(0.0, 1.0, 0.0),"),
            "{source}"
        );
        assert!(
            source.contains("#[event(collected(points: i32))]"),
            "{source}"
        );
        assert!(source.contains("#[ackee::functions]"), "{source}");
        assert!(
            source.contains("fn collect(&mut self, ctx: &mut Context<'_>, by: Entity) -> bool {"),
            "{source}"
        );
        assert!(source.contains("impl Behaviour for Pickup"), "{source}");
    }

    #[test]
    fn writes_cpp_in_the_sdks_shape() {
        let source = cpp(&spec());
        assert!(
            source.contains("class Pickup : public ackee::Component"),
            "{source}"
        );
        assert!(source.contains("ACKEE_COMPONENT(Pickup)"), "{source}");
        assert!(
            source.contains("ACKEE_PROPERTY(std::int32_t, points) = 5;"),
            "{source}"
        );
        assert!(
            source.contains("ACKEE_PROPERTY(float, spin) = 90.0f;"),
            "{source}"
        );
        assert!(
            source.contains("bool collect(ackee::Entity by) {"),
            "{source}"
        );
        assert!(
            source.contains("ACKEE_FUNCTION(collect, ackee::graph, ackee::params(\"by\"))"),
            "{source}"
        );
        assert!(
            source.contains("ACKEE_EVENT(collected, ackee::param<std::int32_t>(\"points\"))"),
            "{source}"
        );
        assert!(source.contains("ACKEE_REGISTER(Pickup);"), "{source}");
    }

    #[test]
    fn writes_a_graph_that_loads() {
        let source = graph(&spec());
        let asset =
            ackee_engine::graph::GraphAsset::parse(&source, std::path::Path::new("P.graph.ron"))
                .unwrap_or_else(|error| panic!("{error}\n{source}"));
        assert_eq!(asset.variables.len(), 4);
        assert_eq!(asset.functions.len(), 1);
        assert_eq!(asset.event_graphs.len(), 1);
    }

    #[test]
    fn refuses_names_and_types_it_cannot_write() {
        assert!(read_spec("9Lives", "", &[], &[], &[]).is_err());
        assert!(read_spec("Ok Name", "", &[], &[], &[]).is_err());
        let bad_type = read_spec(
            "Fine",
            "",
            &[json!({ "name": "x", "type": "matrix" })],
            &[],
            &[],
        );
        assert!(
            bad_type
                .expect_err("a bad type")
                .message
                .contains("is not a type"),
        );
    }

    #[test]
    fn names_files_after_their_type() {
        assert_eq!(snake_case("Pickup"), "pickup");
        assert_eq!(snake_case("PlayerController"), "player_controller");
        assert_eq!(snake_case("HTTPServer"), "h_t_t_p_server");
    }
}
