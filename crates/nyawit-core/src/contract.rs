//! Contract validation: a JSON value against a JSON Schema, and an HTTP
//! exchange against an OpenAPI (or Swagger 2.0) document.
//!
//! The schema validator covers the keywords real API contracts use —
//! `type`, `enum`/`const`, numeric and string bounds, `pattern`, `format`
//! (the common ones), objects (`properties`, `required`,
//! `additionalProperties`, `patternProperties`, `propertyNames`,
//! `dependentRequired`), arrays (`items`, `prefixItems`, `contains`,
//! `uniqueItems`), composition (`allOf`/`anyOf`/`oneOf`/`not`,
//! `if`/`then`/`else`), local `$ref`s (`#/components/schemas/…`,
//! `#/$defs/…`, any JSON Pointer into the root document), boolean
//! schemas, and OpenAPI 3.0's `nullable`. Keywords outside that set are
//! ignored, as JSON Schema's own annotation keywords are; a `$ref` that
//! leaves the document is reported, never fetched.
//!
//! [`OpenApiContract`] matches a request's method and path against the
//! document's path templates, then validates the response's status,
//! declared headers and JSON body (and, on request, the request body)
//! against the operation's schemas. Violations are values, not errors:
//! an exchange that breaks its contract is a failed check, worded for
//! the user, with the JSON path of each offence.

use std::fmt;

use serde_json::{Map, Value};

/// One way a value broke its contract: where (`$.items[0].id`, `$` for
/// the whole value) and what is wrong there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub path: String,
    pub message: String,
}

impl Violation {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// How deep schema/instance recursion may go before it is called a
/// violation: a `$ref` cycle that never descends into the instance
/// (`{"$ref": "#"}`) would otherwise recurse forever.
const MAX_DEPTH: usize = 256;

/// Validates `instance` against `schema`, resolving `$ref`s inside
/// `schema` itself. An empty answer means the value honours the schema.
pub fn validate_json_schema(schema: &Value, instance: &Value) -> Vec<Violation> {
    let mut out = Vec::new();
    validate(schema, schema, instance, "$", 0, &mut out);
    out
}

/// [`validate_json_schema`] with `$ref`s resolved against `root`, for a
/// schema that lives inside a larger document (an OpenAPI operation's).
pub fn validate_json_schema_in(root: &Value, schema: &Value, instance: &Value) -> Vec<Violation> {
    let mut out = Vec::new();
    validate(root, schema, instance, "$", 0, &mut out);
    out
}

/// The JSON type name of a value, as schemas spell it. A whole number is
/// both `number` and `integer`; this answers `integer` for it.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0) {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_matches(wanted: &str, value: &Value) -> bool {
    match wanted {
        "number" => value.is_number(),
        "integer" => type_name(value) == "integer",
        other => type_name(value) == other,
    }
}

/// A value in a message, kept short: a whole body must not flood a
/// report because one field of it was wrong.
fn brief(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 60 {
        format!("{}…", text.chars().take(59).collect::<String>())
    } else {
        text
    }
}

/// `$.name`, or `$["odd name"]` when the key is not identifier-shaped.
fn child_path(path: &str, key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !key.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        format!("{path}.{key}")
    } else {
        format!("{path}[{}]", Value::String(key.to_owned()))
    }
}

/// Resolves a local `$ref` (`#/a/b`, with `~1`/`~0` unescaping) in
/// `root`. Anything else — a URL, another file — is not resolved.
fn resolve_ref<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    let mut current = root;
    for part in pointer.strip_prefix('/')?.split('/') {
        let key = part.replace("~1", "/").replace("~0", "~");
        current = match current {
            Value::Object(map) => map.get(&key)?,
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

#[allow(clippy::too_many_lines)]
fn validate(
    root: &Value,
    schema: &Value,
    instance: &Value,
    path: &str,
    depth: usize,
    out: &mut Vec<Violation>,
) {
    if depth > MAX_DEPTH {
        out.push(Violation::new(path, "schema is nested too deeply"));
        return;
    }
    let schema = match schema {
        Value::Bool(true) => return,
        Value::Bool(false) => {
            out.push(Violation::new(path, "no value is allowed here"));
            return;
        }
        Value::Object(map) => map,
        _ => {
            out.push(Violation::new(path, "the schema itself is not an object"));
            return;
        }
    };

    // A $ref stands beside its siblings in 2020-12 and replaces them in
    // older drafts; validating both readings is the union real contracts
    // rely on (a sibling `nullable` beside a $ref is the common case).
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        match resolve_ref(root, reference) {
            Some(target) => validate(root, target, instance, path, depth + 1, out),
            None => out.push(Violation::new(
                path,
                format!("unresolvable $ref \"{reference}\""),
            )),
        }
    }

    if instance.is_null() && schema.get("nullable").and_then(Value::as_bool) == Some(true) {
        return;
    }

    if let Some(wanted) = schema.get("type") {
        let names: Vec<&str> = match wanted {
            Value::String(name) => vec![name.as_str()],
            Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.is_empty() && !names.iter().any(|name| type_matches(name, instance)) {
            out.push(Violation::new(
                path,
                format!(
                    "expected {}, got {}",
                    names.join(" or "),
                    type_name(instance)
                ),
            ));
            // The remaining keywords mostly assume the type; reporting
            // them too would bury the one fact that matters.
            return;
        }
    }

    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(instance)
    {
        out.push(Violation::new(
            path,
            format!(
                "{} is not one of {}",
                brief(instance),
                brief(&Value::Array(allowed.clone()))
            ),
        ));
    }
    if let Some(constant) = schema.get("const")
        && constant != instance
    {
        out.push(Violation::new(
            path,
            format!("expected {}, got {}", brief(constant), brief(instance)),
        ));
    }

    match instance {
        Value::Number(number) => {
            if let Some(value) = number.as_f64() {
                validate_number(schema, value, path, out);
            }
        }
        Value::String(text) => validate_string(schema, text, path, out),
        Value::Array(items) => validate_array(root, schema, items, path, depth, out),
        Value::Object(fields) => validate_object(root, schema, fields, path, depth, out),
        _ => {}
    }

    // Composition. anyOf/oneOf/not/if judge by whether a branch passes
    // clean, so their branches validate into a scratch list.
    let branch_ok = |branch: &Value| {
        let mut scratch = Vec::new();
        validate(root, branch, instance, path, depth + 1, &mut scratch);
        scratch
    };
    if let Some(branches) = schema.get("allOf").and_then(Value::as_array) {
        for branch in branches {
            validate(root, branch, instance, path, depth + 1, out);
        }
    }
    if let Some(branches) = schema.get("anyOf").and_then(Value::as_array)
        && !branches.iter().any(|branch| branch_ok(branch).is_empty())
    {
        out.push(Violation::new(
            path,
            "does not match any of the anyOf schemas",
        ));
    }
    if let Some(branches) = schema.get("oneOf").and_then(Value::as_array) {
        // An OpenAPI discriminator names the branch outright; when it
        // does, that branch's own violations are the useful report.
        if let Some(branch) = discriminated_branch(root, schema, instance) {
            validate(root, branch, instance, path, depth + 1, out);
        } else {
            let passing = branches
                .iter()
                .filter(|branch| branch_ok(branch).is_empty())
                .count();
            if passing != 1 {
                out.push(Violation::new(
                    path,
                    format!("matches {passing} of the oneOf schemas, expected exactly 1"),
                ));
            }
        }
    }
    if let Some(branch) = schema.get("not")
        && branch_ok(branch).is_empty()
    {
        out.push(Violation::new(path, "matches the forbidden \"not\" schema"));
    }
    if let Some(condition) = schema.get("if") {
        let holds = branch_ok(condition).is_empty();
        if holds {
            if let Some(then) = schema.get("then") {
                validate(root, then, instance, path, depth + 1, out);
            }
        } else if let Some(otherwise) = schema.get("else") {
            validate(root, otherwise, instance, path, depth + 1, out);
        }
    }
}

/// The branch an OpenAPI `discriminator` selects for `instance`, when
/// the schema carries one and the instance names a mapped branch.
fn discriminated_branch<'a>(
    root: &'a Value,
    schema: &Map<String, Value>,
    instance: &Value,
) -> Option<&'a Value> {
    let discriminator = schema.get("discriminator")?.as_object()?;
    let property = discriminator.get("propertyName")?.as_str()?;
    let named = instance.as_object()?.get(property)?.as_str()?;
    let mapping = discriminator.get("mapping")?.as_object()?;
    let target = mapping.get(named)?.as_str()?;
    // A mapping value is a $ref or a bare schema name.
    if target.starts_with('#') {
        resolve_ref(root, target)
    } else {
        resolve_ref(root, &format!("#/components/schemas/{target}"))
    }
}

fn validate_number(schema: &Map<String, Value>, value: f64, path: &str, out: &mut Vec<Violation>) {
    let bound = |key: &str| schema.get(key).and_then(Value::as_f64);
    // Draft 4 spells exclusive bounds as booleans beside minimum/maximum;
    // later drafts (and OpenAPI 3.1) as numbers of their own.
    let exclusive = |key: &str| schema.get(key).and_then(Value::as_bool) == Some(true);
    if let Some(min) = bound("minimum") {
        if exclusive("exclusiveMinimum") && value <= min {
            out.push(Violation::new(path, format!("{value} is not above {min}")));
        } else if !exclusive("exclusiveMinimum") && value < min {
            out.push(Violation::new(path, format!("{value} is below {min}")));
        }
    }
    if let Some(max) = bound("maximum") {
        if exclusive("exclusiveMaximum") && value >= max {
            out.push(Violation::new(path, format!("{value} is not below {max}")));
        } else if !exclusive("exclusiveMaximum") && value > max {
            out.push(Violation::new(path, format!("{value} is above {max}")));
        }
    }
    if let Some(min) = bound("exclusiveMinimum")
        && value <= min
    {
        out.push(Violation::new(path, format!("{value} is not above {min}")));
    }
    if let Some(max) = bound("exclusiveMaximum")
        && value >= max
    {
        out.push(Violation::new(path, format!("{value} is not below {max}")));
    }
    if let Some(step) = bound("multipleOf")
        && step != 0.0
    {
        let quotient = value / step;
        if (quotient - quotient.round()).abs() > 1e-9 {
            out.push(Violation::new(
                path,
                format!("{value} is not a multiple of {step}"),
            ));
        }
    }
}

fn validate_string(schema: &Map<String, Value>, text: &str, path: &str, out: &mut Vec<Violation>) {
    let length = text.chars().count() as u64;
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && length < min
    {
        out.push(Violation::new(
            path,
            format!("\"{text}\" is shorter than {min} characters"),
        ));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
        && length > max
    {
        out.push(Violation::new(
            path,
            format!("is longer than {max} characters ({length})"),
        ));
    }
    if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
        match regex::Regex::new(pattern) {
            Ok(regex) => {
                if !regex.is_match(text) {
                    out.push(Violation::new(
                        path,
                        format!("\"{text}\" does not match /{pattern}/"),
                    ));
                }
            }
            Err(e) => out.push(Violation::new(
                path,
                format!("the schema's pattern /{pattern}/ is invalid: {e}"),
            )),
        }
    }
    if let Some(format) = schema.get("format").and_then(Value::as_str)
        && let Some(why) = format_violation(format, text)
    {
        out.push(Violation::new(
            path,
            format!("\"{text}\" is not a valid {format} ({why})"),
        ));
    }
}

/// The formats worth asserting. JSON Schema treats `format` as an
/// annotation unless asserted; a contract check asserts the ones with
/// an unambiguous shape and lets the rest (password, binary, …) pass.
fn format_violation(format: &str, text: &str) -> Option<&'static str> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match format {
        "uuid" => {
            let parts: Vec<&str> = text.split('-').collect();
            let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
            (parts.len() != 5
                || !hex(parts[0], 8)
                || !hex(parts[1], 4)
                || !hex(parts[2], 4)
                || !hex(parts[3], 4)
                || !hex(parts[4], 12))
            .then_some("expected 8-4-4-4-12 hex digits")
        }
        "email" => {
            let mut halves = text.split('@');
            let ok = matches!(
                (halves.next(), halves.next(), halves.next()),
                (Some(local), Some(domain), None)
                    if !local.is_empty()
                        && domain.contains('.')
                        && !domain.starts_with('.')
                        && !domain.ends_with('.')
                        && !text.contains(char::is_whitespace)
            );
            (!ok).then_some("expected local@domain")
        }
        "date" => {
            let parts: Vec<&str> = text.split('-').collect();
            let ok = parts.len() == 3
                && parts[0].len() == 4
                && digits(parts[0])
                && parts[1].len() == 2
                && digits(parts[1])
                && (1..=12).contains(&parts[1].parse::<u32>().unwrap_or(0))
                && parts[2].len() == 2
                && digits(parts[2])
                && (1..=31).contains(&parts[2].parse::<u32>().unwrap_or(0));
            (!ok).then_some("expected YYYY-MM-DD")
        }
        "date-time" => {
            let (date, time) = text.split_once(['T', 't']).unwrap_or(("", ""));
            let ok = format_violation("date", date).is_none()
                && time.is_ascii()
                && time.len() >= 8
                && digits(&time[0..2])
                && time.as_bytes().get(2) == Some(&b':')
                && digits(&time[3..5])
                && time.as_bytes().get(5) == Some(&b':')
                && digits(&time[6..8]);
            (!ok).then_some("expected an RFC 3339 date-time")
        }
        "time" => {
            let ok = text.is_ascii()
                && text.len() >= 8
                && digits(&text[0..2])
                && text.as_bytes().get(2) == Some(&b':')
                && digits(&text[3..5]);
            (!ok).then_some("expected HH:MM:SS")
        }
        "ipv4" => text
            .parse::<std::net::Ipv4Addr>()
            .is_err()
            .then_some("expected a dotted quad"),
        "ipv6" => text
            .parse::<std::net::Ipv6Addr>()
            .is_err()
            .then_some("expected an IPv6 address"),
        "uri" | "url" | "uri-reference" => {
            let ok = format == "uri-reference"
                || text.split_once(':').is_some_and(|(scheme, rest)| {
                    !scheme.is_empty()
                        && scheme
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
                        && !rest.is_empty()
                });
            (!ok).then_some("expected scheme:…")
        }
        "byte" => {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(text)
                .is_err()
                .then_some("expected base64")
        }
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
fn validate_array(
    root: &Value,
    schema: &Map<String, Value>,
    items: &[Value],
    path: &str,
    depth: usize,
    out: &mut Vec<Violation>,
) {
    let count = items.len() as u64;
    if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
        && count < min
    {
        out.push(Violation::new(
            path,
            format!("has {count} items, fewer than {min}"),
        ));
    }
    if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
        && count > max
    {
        out.push(Violation::new(
            path,
            format!("has {count} items, more than {max}"),
        ));
    }
    if schema.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
        for (i, item) in items.iter().enumerate() {
            if items[..i].contains(item) {
                out.push(Violation::new(
                    &format!("{path}[{i}]"),
                    "duplicates an earlier item",
                ));
            }
        }
    }
    // 2020-12: prefixItems for the head, items for the rest. Older
    // drafts: items as a list is the tuple, additionalItems the rest.
    let prefix = schema.get("prefixItems").and_then(Value::as_array);
    if let Some(prefix) = prefix {
        for (i, (branch, item)) in prefix.iter().zip(items).enumerate() {
            validate(root, branch, item, &format!("{path}[{i}]"), depth + 1, out);
        }
    }
    match schema.get("items") {
        Some(Value::Array(tuple)) => {
            for (i, (branch, item)) in tuple.iter().zip(items).enumerate() {
                validate(root, branch, item, &format!("{path}[{i}]"), depth + 1, out);
            }
            if let Some(rest) = schema.get("additionalItems") {
                for (i, item) in items.iter().enumerate().skip(tuple.len()) {
                    validate(root, rest, item, &format!("{path}[{i}]"), depth + 1, out);
                }
            }
        }
        Some(branch) => {
            let start = prefix.map_or(0, Vec::len);
            for (i, item) in items.iter().enumerate().skip(start) {
                validate(root, branch, item, &format!("{path}[{i}]"), depth + 1, out);
            }
        }
        None => {}
    }
    if let Some(branch) = schema.get("contains") {
        let matching = items
            .iter()
            .filter(|item| {
                let mut scratch = Vec::new();
                validate(root, branch, item, path, depth + 1, &mut scratch);
                scratch.is_empty()
            })
            .count() as u64;
        let min = schema
            .get("minContains")
            .and_then(Value::as_u64)
            .unwrap_or(1);
        if matching < min {
            out.push(Violation::new(
                path,
                format!("only {matching} items match \"contains\", expected at least {min}"),
            ));
        }
        if let Some(max) = schema.get("maxContains").and_then(Value::as_u64)
            && matching > max
        {
            out.push(Violation::new(
                path,
                format!("{matching} items match \"contains\", expected at most {max}"),
            ));
        }
    }
}

#[allow(clippy::too_many_lines)]
fn validate_object(
    root: &Value,
    schema: &Map<String, Value>,
    fields: &Map<String, Value>,
    path: &str,
    depth: usize,
    out: &mut Vec<Violation>,
) {
    let count = fields.len() as u64;
    if let Some(min) = schema.get("minProperties").and_then(Value::as_u64)
        && count < min
    {
        out.push(Violation::new(
            path,
            format!("has {count} properties, fewer than {min}"),
        ));
    }
    if let Some(max) = schema.get("maxProperties").and_then(Value::as_u64)
        && count > max
    {
        out.push(Violation::new(
            path,
            format!("has {count} properties, more than {max}"),
        ));
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !fields.contains_key(name) {
                out.push(Violation::new(
                    path,
                    format!("missing required property \"{name}\""),
                ));
            }
        }
    }
    if let Some(dependent) = schema.get("dependentRequired").and_then(Value::as_object) {
        for (name, needs) in dependent {
            if fields.contains_key(name)
                && let Some(needs) = needs.as_array()
            {
                for need in needs.iter().filter_map(Value::as_str) {
                    if !fields.contains_key(need) {
                        out.push(Violation::new(
                            path,
                            format!("\"{name}\" requires \"{need}\" beside it"),
                        ));
                    }
                }
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let patterns: Vec<(regex::Regex, &Value)> = schema
        .get("patternProperties")
        .and_then(Value::as_object)
        .map_or_default(|map| {
            map.iter()
                .filter_map(|(pattern, branch)| {
                    regex::Regex::new(pattern).ok().map(|re| (re, branch))
                })
                .collect()
        });
    if let Some(names) = schema.get("propertyNames") {
        for key in fields.keys() {
            let mut scratch = Vec::new();
            validate(
                root,
                names,
                &Value::String(key.clone()),
                path,
                depth + 1,
                &mut scratch,
            );
            for violation in scratch {
                out.push(Violation::new(
                    path,
                    format!("property name \"{key}\": {}", violation.message),
                ));
            }
        }
    }
    for (key, value) in fields {
        let here = child_path(path, key);
        let mut matched = false;
        if let Some(branch) = properties.and_then(|map| map.get(key)) {
            matched = true;
            validate(root, branch, value, &here, depth + 1, out);
        }
        for (pattern, branch) in &patterns {
            if pattern.is_match(key) {
                matched = true;
                validate(root, branch, value, &here, depth + 1, out);
            }
        }
        if !matched {
            match schema.get("additionalProperties") {
                Some(Value::Bool(false)) => out.push(Violation::new(
                    &here,
                    format!("additional property \"{key}\" is not allowed"),
                )),
                Some(branch) => validate(root, branch, value, &here, depth + 1, out),
                None => {}
            }
        }
    }
}

// ── OpenAPI ─────────────────────────────────────────────────────────────────

/// An OpenAPI 3.x or Swagger 2.0 document, ready to check exchanges
/// against. The document is kept whole so `$ref`s resolve inside it.
#[derive(Debug, Clone)]
pub struct OpenApiContract {
    spec: Value,
}

impl OpenApiContract {
    /// Wraps a parsed document. Refuses one that is neither OpenAPI nor
    /// Swagger, so a wrong file fails at load, not per request.
    pub fn new(spec: Value) -> Result<Self, String> {
        let object = spec
            .as_object()
            .ok_or("the contract is not an OpenAPI document (not an object)")?;
        if !object.contains_key("openapi") && !object.contains_key("swagger") {
            return Err(
                "the contract is not an OpenAPI document (no \"openapi\" or \"swagger\" key)"
                    .to_owned(),
            );
        }
        if !object.get("paths").is_some_and(Value::is_object) {
            return Err("the OpenAPI document has no \"paths\" object".to_owned());
        }
        Ok(Self { spec })
    }

    /// The document's title and version, for naming it in a report.
    pub fn title(&self) -> String {
        let info = self.spec.get("info");
        let title = info
            .and_then(|info| info.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("OpenAPI");
        match info
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
        {
            Some(version) => format!("{title} {version}"),
            None => title.to_owned(),
        }
    }

    /// The operation for `method` + `url` (a full URL or a bare path),
    /// following a `$ref` on the path item or the operation itself.
    /// `Err` words why there is none, as a violation message.
    fn operation(&self, method: &str, url: &str) -> Result<&Value, String> {
        let path = self.request_path(url);
        let paths = self
            .spec
            .get("paths")
            .and_then(Value::as_object)
            .ok_or("the OpenAPI document has no paths")?;
        // An exact template beats a parameterised one that also fits;
        // among parameterised fits, the one with more literal segments.
        let mut best: Option<(usize, &Value)> = None;
        for (template, item) in paths {
            if let Some(literals) = template_matches(template, &path)
                && best.is_none_or(|(score, _)| literals > score)
            {
                best = Some((literals, item));
            }
        }
        let Some((_, item)) = best else {
            return Err(format!("no path in the contract matches {path}"));
        };
        let item = self.deref(item);
        let operation = item.get(method.to_ascii_lowercase()).ok_or_else(|| {
            format!(
                "the contract has no {} operation for {path}",
                method.to_uppercase()
            )
        })?;
        Ok(self.deref(operation))
    }

    fn deref<'a>(&'a self, value: &'a Value) -> &'a Value {
        match value
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| resolve_ref(&self.spec, reference))
        {
            Some(target) => target,
            None => value,
        }
    }

    /// The path a request went to, as the document's templates spell it:
    /// scheme, host and query off, and the server's base path (the first
    /// `servers` entry, or Swagger's `basePath`) stripped when present.
    fn request_path(&self, url: &str) -> String {
        let mut path = url_path(url);
        let base = self
            .spec
            .get("basePath")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                self.spec
                    .get("servers")
                    .and_then(Value::as_array)
                    .and_then(|servers| servers.first())
                    .and_then(|server| server.get("url"))
                    .and_then(Value::as_str)
                    .map(url_path)
            });
        if let Some(base) = base
            && base.len() > 1
            && let Some(rest) = path.strip_prefix(&base)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            path = if rest.is_empty() {
                "/".to_owned()
            } else {
                rest.to_owned()
            };
        }
        path
    }

    /// Checks a response: the operation exists, the status is one it
    /// declares (exact, `2XX`-style, or `default`), every required
    /// declared header is present and fits its schema, and a JSON body
    /// fits the declared content schema. `headers` are the wire headers
    /// as `(name, value)` pairs, any case.
    pub fn validate_response(
        &self,
        method: &str,
        url: &str,
        status: u16,
        headers: &[(String, String)],
        body: &str,
    ) -> Vec<Violation> {
        let operation = match self.operation(method, url) {
            Ok(operation) => operation,
            Err(why) => return vec![Violation::new("$", why)],
        };
        let responses = operation.get("responses").and_then(Value::as_object);
        let declared = responses.and_then(|responses| {
            responses
                .get(&status.to_string())
                .or_else(|| responses.get(&format!("{}XX", status / 100)))
                .or_else(|| responses.get("default"))
        });
        let Some(declared) = declared else {
            return vec![Violation::new(
                "$",
                format!("status {status} is not declared for this operation"),
            )];
        };
        let declared = self.deref(declared);
        let mut out = Vec::new();

        if let Some(declared_headers) = declared.get("headers").and_then(Value::as_object) {
            for (name, header) in declared_headers {
                let header = self.deref(header);
                let found = headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name));
                match found {
                    None => {
                        if header.get("required").and_then(Value::as_bool) == Some(true) {
                            out.push(Violation::new(
                                "$headers",
                                format!("missing required header \"{name}\""),
                            ));
                        }
                    }
                    Some((_, value)) => {
                        if let Some(schema) = header.get("schema") {
                            let coerced = coerce_header(value, schema);
                            for violation in validate_json_schema_in(&self.spec, schema, &coerced) {
                                out.push(Violation::new(
                                    &format!("$headers.{name}"),
                                    violation.message,
                                ));
                            }
                        }
                    }
                }
            }
        }

        let content_type = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.as_str());
        out.extend(self.validate_body(declared, content_type, body, "response"));
        out
    }

    /// Checks a request body against the operation's `requestBody`
    /// (OpenAPI 3) or body parameter (Swagger 2.0). No declared body
    /// means nothing to check.
    pub fn validate_request(
        &self,
        method: &str,
        url: &str,
        content_type: Option<&str>,
        body: &str,
    ) -> Vec<Violation> {
        let operation = match self.operation(method, url) {
            Ok(operation) => operation,
            Err(why) => return vec![Violation::new("$", why)],
        };
        if let Some(request_body) = operation.get("requestBody") {
            let request_body = self.deref(request_body);
            if body.trim().is_empty() {
                return if request_body.get("required").and_then(Value::as_bool) == Some(true) {
                    vec![Violation::new(
                        "$",
                        "the request body is required but empty",
                    )]
                } else {
                    Vec::new()
                };
            }
            return self.validate_body(request_body, content_type, body, "request");
        }
        // Swagger 2.0: a parameter with `in: body` carries the schema.
        if let Some(parameters) = operation.get("parameters").and_then(Value::as_array) {
            for parameter in parameters {
                let parameter = self.deref(parameter);
                if parameter.get("in").and_then(Value::as_str) == Some("body")
                    && let Some(schema) = parameter.get("schema")
                {
                    return self.validate_json_body(schema, body, "request");
                }
            }
        }
        Vec::new()
    }

    /// The body half of a response/requestBody object: pick the content
    /// entry for `content_type`, then its schema. Swagger 2.0 puts the
    /// schema directly on the response.
    fn validate_body(
        &self,
        declared: &Value,
        content_type: Option<&str>,
        body: &str,
        side: &str,
    ) -> Vec<Violation> {
        if let Some(schema) = declared.get("schema") {
            return self.validate_json_body(schema, body, side);
        }
        let Some(content) = declared.get("content").and_then(Value::as_object) else {
            return Vec::new();
        };
        if content.is_empty() {
            return Vec::new();
        }
        let wanted = content_type.map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or(value)
                .trim()
                .to_ascii_lowercase()
        });
        let entry = wanted.as_deref().and_then(|wanted| {
            content.iter().find(|(media, _)| {
                let media = media.to_ascii_lowercase();
                media == wanted
                    || media == "*/*"
                    || media
                        .strip_suffix("/*")
                        .is_some_and(|kind| wanted.starts_with(&format!("{kind}/")))
            })
        });
        let entry = match entry {
            Some((_, entry)) => entry,
            None if content.len() == 1 => content.values().next().expect("one entry"),
            None => {
                return vec![Violation::new(
                    "$",
                    format!(
                        "{side} content type {} is not declared (declared: {})",
                        wanted.as_deref().unwrap_or("(none)"),
                        content.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                )];
            }
        };
        match entry.get("schema") {
            Some(schema) => self.validate_json_body(schema, body, side),
            None => Vec::new(),
        }
    }

    fn validate_json_body(&self, schema: &Value, body: &str, side: &str) -> Vec<Violation> {
        if body.trim().is_empty() {
            return vec![Violation::new(
                "$",
                format!("the {side} body is empty but the contract declares a schema for it"),
            )];
        }
        match serde_json::from_str::<Value>(body) {
            Ok(instance) => validate_json_schema_in(&self.spec, schema, &instance),
            Err(e) => vec![Violation::new(
                "$",
                format!("the {side} body is not JSON ({e})"),
            )],
        }
    }
}

/// A header value as the JSON value its schema expects: numbers and
/// booleans parsed, everything else the string itself.
fn coerce_header(value: &str, schema: &Value) -> Value {
    match schema.get("type").and_then(Value::as_str) {
        Some("integer") => value
            .trim()
            .parse::<i64>()
            .map_or_else(|_| Value::String(value.to_owned()), Value::from),
        Some("number") => value
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| Value::String(value.to_owned()), Value::Number),
        Some("boolean") => match value.trim() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(value.to_owned()),
        },
        _ => Value::String(value.to_owned()),
    }
}

/// The path of a URL (or a bare path), query and fragment off,
/// percent-escapes in segments decoded so a template's literal segment
/// can match what went on the wire.
fn url_path(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let path = match without_query.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(at) => &rest[at..],
            None => "/",
        },
        None => without_query,
    };
    let decoded: Vec<String> = path.split('/').map(percent_decode).collect();
    let joined = decoded.join("/");
    if joined.is_empty() {
        "/".to_owned()
    } else if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    }
}

fn percent_decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            // `hi` and `lo` are hex digits, so the byte is at most 255.
            out.push(u8::try_from(hi * 16 + lo).unwrap_or(u8::MAX));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `path` fits a path template (`/pets/{id}`), answering how
/// many segments matched literally so the most specific template wins.
/// A trailing slash is forgiven on either side.
fn template_matches(template: &str, path: &str) -> Option<usize> {
    fn segments(text: &str) -> Vec<&str> {
        text.trim_end_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect()
    }
    let template = segments(template);
    let path = segments(path);
    if template.len() != path.len() {
        return None;
    }
    let mut literals = 0;
    for (want, got) in template.iter().zip(&path) {
        if want.starts_with('{') && want.ends_with('}') {
            if got.is_empty() {
                return None;
            }
        } else if want == got {
            literals += 1;
        } else {
            return None;
        }
    }
    Some(literals)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn violations(schema: &Value, instance: &Value) -> Vec<String> {
        validate_json_schema(schema, instance)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn objects_report_missing_extra_and_wrong_fields_by_path() {
        let schema = json!({
            "type": "object",
            "required": ["id", "name"],
            "additionalProperties": false,
            "properties": {
                "id": {"type": "integer", "minimum": 1},
                "name": {"type": "string", "minLength": 2},
                "tags": {"type": "array", "items": {"type": "string"}, "uniqueItems": true}
            }
        });
        assert!(violations(&schema, &json!({"id": 1, "name": "ab"})).is_empty());
        let bad = violations(
            &schema,
            &json!({"id": 0, "tags": ["x", "x", 3], "extra": true}),
        );
        assert!(
            bad.iter()
                .any(|v| v.contains("missing required property \"name\"")),
            "{bad:?}"
        );
        assert!(bad.iter().any(|v| v.starts_with("$.id:")), "{bad:?}");
        assert!(
            bad.iter().any(|v| v.starts_with("$.tags[1]: duplicates")),
            "{bad:?}"
        );
        assert!(
            bad.iter()
                .any(|v| v.starts_with("$.tags[2]: expected string")),
            "{bad:?}"
        );
        assert!(
            bad.iter().any(|v| v.starts_with("$.extra: additional")),
            "{bad:?}"
        );
    }

    #[test]
    fn refs_composition_and_nullable_resolve_inside_the_document() {
        let schema = json!({
            "$defs": {"positive": {"type": "number", "exclusiveMinimum": 0}},
            "type": "object",
            "properties": {
                "price": {"$ref": "#/$defs/positive"},
                "note": {"type": "string", "nullable": true},
                "kind": {"oneOf": [{"const": "a"}, {"const": "b"}]},
                "any": {"anyOf": [{"type": "string"}, {"type": "integer"}]},
                "never": {"not": {"type": "string"}}
            }
        });
        assert!(
            violations(
                &schema,
                &json!({"price": 1.5, "note": null, "kind": "b", "any": 3, "never": 1})
            )
            .is_empty()
        );
        let bad = violations(
            &schema,
            &json!({"price": 0, "kind": "c", "any": true, "never": "x"}),
        );
        assert_eq!(bad.len(), 4, "{bad:?}");
    }

    #[test]
    fn strings_numbers_and_formats_are_checked() {
        let schema = json!({
            "type": "object",
            "properties": {
                "email": {"type": "string", "format": "email"},
                "id": {"type": "string", "format": "uuid"},
                "code": {"type": "string", "pattern": "^[A-Z]{3}-\\d+$"},
                "ratio": {"type": "number", "multipleOf": 0.25, "maximum": 1}
            }
        });
        assert!(
            violations(
                &schema,
                &json!({
                    "email": "a@b.co",
                    "id": "123e4567-e89b-12d3-a456-426614174000",
                    "code": "ABC-12",
                    "ratio": 0.5
                })
            )
            .is_empty()
        );
        let bad = violations(
            &schema,
            &json!({
                "email": "nope", "id": "x", "code": "abc", "ratio": 0.3
            }),
        );
        assert_eq!(bad.len(), 4, "{bad:?}");
    }

    #[test]
    fn a_ref_cycle_is_a_violation_not_a_hang() {
        let bad = violations(&json!({"$ref": "#"}), &json!(1));
        assert!(bad.iter().any(|v| v.contains("too deeply")), "{bad:?}");
        let bad = violations(&json!({"$ref": "https://example.com/x.json"}), &json!(1));
        assert!(bad.iter().any(|v| v.contains("unresolvable")), "{bad:?}");
    }

    fn contract() -> OpenApiContract {
        OpenApiContract::new(json!({
            "openapi": "3.0.3",
            "info": {"title": "Pets", "version": "1"},
            "servers": [{"url": "https://api.example.com/v1"}],
            "paths": {
                "/pets/{id}": {"get": {"responses": {
                    "200": {
                        "description": "ok",
                        "headers": {"X-Total": {"required": true, "schema": {"type": "integer"}}},
                        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}
                    },
                    "404": {"description": "gone"}
                }}},
                "/pets/mine": {"get": {"responses": {"200": {"description": "ok"}}}},
                "/pets": {"post": {
                    "requestBody": {"required": true, "content": {"application/json": {
                        "schema": {"type": "object", "required": ["name"],
                                   "properties": {"name": {"type": "string"}}}
                    }}},
                    "responses": {"2XX": {"description": "made"}}
                }}
            },
            "components": {"schemas": {"Pet": {
                "type": "object", "required": ["id"],
                "properties": {"id": {"type": "integer"}}
            }}}
        }))
        .unwrap()
    }

    #[test]
    fn an_openapi_response_is_checked_against_its_operation() {
        let contract = contract();
        let headers = vec![
            (
                "Content-Type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            ),
            ("x-total".to_owned(), "3".to_owned()),
        ];
        assert!(
            contract
                .validate_response(
                    "GET",
                    "https://api.example.com/v1/pets/7?x=1",
                    200,
                    &headers,
                    "{\"id\": 7}"
                )
                .is_empty()
        );
        // The literal template wins over /pets/{id}: no header demanded.
        assert!(
            contract
                .validate_response("GET", "https://api.example.com/v1/pets/mine", 200, &[], "")
                .is_empty()
        );
        let bad = contract.validate_response(
            "GET",
            "https://api.example.com/v1/pets/7",
            200,
            &[("content-type".to_owned(), "application/json".to_owned())],
            "{\"id\": \"seven\"}",
        );
        assert!(bad.iter().any(|v| v.message.contains("X-Total")), "{bad:?}");
        assert!(bad.iter().any(|v| v.path == "$.id"), "{bad:?}");
        let undeclared = contract.validate_response(
            "GET",
            "https://api.example.com/v1/pets/7",
            500,
            &headers,
            "{}",
        );
        assert!(
            undeclared[0].message.contains("500 is not declared"),
            "{undeclared:?}"
        );
        let unknown = contract.validate_response("DELETE", "/nope", 200, &[], "");
        assert!(unknown[0].message.contains("no path"), "{unknown:?}");
    }

    #[test]
    fn an_openapi_request_body_is_checked_too() {
        let contract = contract();
        assert!(
            contract
                .validate_request(
                    "POST",
                    "/v1/pets",
                    Some("application/json"),
                    "{\"name\": \"a\"}"
                )
                .is_empty()
        );
        let bad = contract.validate_request("POST", "/v1/pets", Some("application/json"), "{}");
        assert!(bad[0].message.contains("\"name\""), "{bad:?}");
        let empty = contract.validate_request("POST", "/v1/pets", None, "");
        assert!(empty[0].message.contains("required"), "{empty:?}");
    }
}
