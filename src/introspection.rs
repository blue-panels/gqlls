//! The schema of a server from the JSON of its introspection.
//!
//! A server tells its schema by the query of introspection; the client keeps
//! the JSON of the response.  apollo-compiler reads a schema from SDL only,
//! so the JSON is printed as SDL first: the types, their fields and
//! arguments, the values of the enums, the members of the unions, the
//! interfaces, the directives with their descriptions and defaults.  The
//! built-in scalars and directives and the types of the introspection itself
//! are left out: the schema builder has them.
//!
//! The JSON may be the whole response (`{"data": {"__schema": ...}}`), its
//! data, or `__schema` alone.  A response with errors and no schema is an
//! error with the first message.

use apollo_compiler::Schema;
use apollo_compiler::validation::Valid;
use serde_json::Value;
use std::fmt::Write;

/// Why a JSON gives no schema
#[derive(Debug)]
pub enum Error {
    /// The text is no JSON
    Json(String),
    /// The JSON has no `__schema` with `types`; the message of the server when it has one
    NoSchema(String),
    /// The SDL made of it does not read as a valid schema: the messages of apollo-compiler
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Json(m) => write!(f, "the schema is no JSON: {m}"),
            Error::NoSchema(m) => write!(f, "no schema in the JSON: {m}"),
            Error::Invalid(m) => write!(f, "the schema is not valid: {m}"),
        }
    }
}

const BUILT_IN_SCALARS: &[&str] = &["String", "Int", "Float", "Boolean", "ID"];
// those apollo-compiler has; @oneOf, which graphql-js 17 has too, is printed as the server tells it
const BUILT_IN_DIRECTIVES: &[&str] = &["skip", "include", "deprecated", "specifiedBy"];

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn list_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// The `__schema` of a JSON: the response, its data, or itself
fn schema_of(json: &Value) -> Result<&Value, Error> {
    let mut s = json;
    if let Some(data) = s.get("data").filter(|d| d.is_object()) {
        s = data;
    }
    if let Some(inner) = s.get("__schema").filter(|d| d.is_object()) {
        s = inner;
    }
    if s.get("types").and_then(Value::as_array).is_some() {
        return Ok(s);
    }
    let message = json
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
        .and_then(|e| str_of(e, "message"))
        .unwrap_or("no __schema with types in it");
    Err(Error::NoSchema(message.to_string()))
}

/// A reference to a type as GraphQL writes it: `[Order!]!`
fn type_ref(r: &Value) -> String {
    match str_of(r, "kind") {
        Some("NON_NULL") => format!("{}!", type_ref(r.get("ofType").unwrap_or(&Value::Null))),
        Some("LIST") => format!("[{}]", type_ref(r.get("ofType").unwrap_or(&Value::Null))),
        _ => str_of(r, "name").unwrap_or("Unknown").to_string(),
    }
}

/// A description, as a block string at the indent
fn description(out: &mut String, v: &Value, indent: &str) {
    if let Some(text) = str_of(v, "description").filter(|t| !t.is_empty()) {
        let escaped = text.replace("\"\"\"", "\\\"\"\"");
        let _ = writeln!(out, "{indent}\"\"\"");
        for line in escaped.lines() {
            let _ = writeln!(out, "{indent}{line}");
        }
        let _ = writeln!(out, "{indent}\"\"\"");
    }
}

/// A string as GraphQL writes it
fn string_value(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// `@deprecated(reason: ...)` of a field, an argument or a value that is deprecated
fn deprecated(v: &Value) -> String {
    if v.get("isDeprecated").and_then(Value::as_bool) != Some(true) {
        return String::new();
    }
    match str_of(v, "deprecationReason") {
        None | Some("No longer supported") => " @deprecated".to_string(),
        Some(reason) => format!(" @deprecated(reason: {})", string_value(reason)),
    }
}

/// The arguments of a field or a directive, or the fields of an input type
fn input_value(v: &Value) -> String {
    let mut text = format!(
        "{}: {}",
        str_of(v, "name").unwrap_or("unknown"),
        type_ref(v.get("type").unwrap_or(&Value::Null))
    );
    // the default comes as the text of a GraphQL value
    if let Some(default) = str_of(v, "defaultValue") {
        let _ = write!(text, " = {default}");
    }
    text + &deprecated(v)
}

fn arguments(out: &mut String, args: &[Value], indent: &str) {
    if args.is_empty() {
        return;
    }
    let described = args.iter().any(|a| str_of(a, "description").is_some_and(|d| !d.is_empty()));
    if !described {
        let list: Vec<String> = args.iter().map(input_value).collect();
        let _ = write!(out, "({})", list.join(", "));
        return;
    }
    // arguments with descriptions, one a line
    out.push_str("(\n");
    let inner = format!("{indent}  ");
    for a in args {
        description(out, a, &inner);
        let _ = writeln!(out, "{inner}{}", input_value(a));
    }
    let _ = write!(out, "{indent})");
}

fn implements(t: &Value) -> String {
    let names: Vec<&str> = list_of(t, "interfaces").iter().filter_map(|i| str_of(i, "name")).collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" implements {}", names.join(" & "))
    }
}

fn print_type(out: &mut String, t: &Value) {
    let Some(name) = str_of(t, "name") else { return };
    if name.starts_with("__") || BUILT_IN_SCALARS.contains(&name) {
        return;
    }
    description(out, t, "");
    match str_of(t, "kind") {
        Some("SCALAR") => {
            let _ = write!(out, "scalar {name}");
            if let Some(url) = str_of(t, "specifiedByURL") {
                let _ = write!(out, " @specifiedBy(url: {})", string_value(url));
            }
            out.push('\n');
        }
        Some("UNION") => {
            let members: Vec<&str> =
                list_of(t, "possibleTypes").iter().filter_map(|p| str_of(p, "name")).collect();
            let _ = writeln!(out, "union {name} = {}", members.join(" | "));
        }
        Some("ENUM") => {
            let _ = writeln!(out, "enum {name} {{");
            for v in list_of(t, "enumValues") {
                description(out, v, "  ");
                let _ = writeln!(out, "  {}{}", str_of(v, "name").unwrap_or("UNKNOWN"), deprecated(v));
            }
            out.push_str("}\n");
        }
        Some("INPUT_OBJECT") => {
            let one_of = if t.get("isOneOf").and_then(Value::as_bool) == Some(true) {
                " @oneOf"
            } else {
                ""
            };
            let _ = writeln!(out, "input {name}{one_of} {{");
            for f in list_of(t, "inputFields") {
                description(out, f, "  ");
                let _ = writeln!(out, "  {}", input_value(f));
            }
            out.push_str("}\n");
        }
        kind => {
            let keyword = if kind == Some("INTERFACE") { "interface" } else { "type" };
            let _ = writeln!(out, "{keyword} {name}{} {{", implements(t));
            for f in list_of(t, "fields") {
                description(out, f, "  ");
                let _ = write!(out, "  {}", str_of(f, "name").unwrap_or("unknown"));
                arguments(out, list_of(f, "args"), "  ");
                let _ = writeln!(
                    out,
                    ": {}{}",
                    type_ref(f.get("type").unwrap_or(&Value::Null)),
                    deprecated(f)
                );
            }
            out.push_str("}\n");
        }
    }
    out.push('\n');
}

fn print_directive(out: &mut String, d: &Value) {
    let Some(name) = str_of(d, "name") else { return };
    if BUILT_IN_DIRECTIVES.contains(&name) {
        return;
    }
    description(out, d, "");
    let _ = write!(out, "directive @{name}");
    arguments(out, list_of(d, "args"), "");
    if d.get("isRepeatable").and_then(Value::as_bool) == Some(true) {
        out.push_str(" repeatable");
    }
    let locations: Vec<&str> = list_of(d, "locations").iter().filter_map(Value::as_str).collect();
    let _ = writeln!(out, " on {}\n", locations.join(" | "));
}

/// The SDL of the JSON of an introspection
pub fn to_sdl(json: &Value) -> Result<String, Error> {
    let s = schema_of(json)?;
    let mut out = String::new();
    let root = |key: &str| s.get(key).and_then(|r| str_of(r, "name")).map(str::to_string);
    let (query, mutation, subscription) = (root("queryType"), root("mutationType"), root("subscriptionType"));
    // the roots always named: a type Mutation is no root of mutations unless the server says so
    if query.is_some() || mutation.is_some() || subscription.is_some() {
        out.push_str("schema {\n");
        for (op, name) in [("query", &query), ("mutation", &mutation), ("subscription", &subscription)] {
            if let Some(n) = name {
                let _ = writeln!(out, "  {op}: {n}");
            }
        }
        out.push_str("}\n\n");
    }
    let directives = list_of(s, "directives");
    for d in directives {
        print_directive(&mut out, d);
    }
    // an input of @oneOf from a server that does not list the directive
    let one_of_used = list_of(s, "types").iter().any(|t| t.get("isOneOf").and_then(Value::as_bool) == Some(true));
    if one_of_used && !directives.iter().any(|d| str_of(d, "name") == Some("oneOf")) {
        out.push_str("directive @oneOf on INPUT_OBJECT\n\n");
    }
    for t in list_of(s, "types") {
        print_type(&mut out, t);
    }
    Ok(out)
}

/// The schema of the text of the JSON of an introspection, `path` naming it in messages
pub fn read(text: &str, path: &str) -> Result<Valid<Schema>, Error> {
    let json: Value = serde_json::from_str(text).map_err(|e| Error::Json(e.to_string()))?;
    let sdl = to_sdl(&json)?;
    Schema::parse_and_validate(sdl, path).map_err(|e| Error::Invalid(e.errors.to_string()))
}
