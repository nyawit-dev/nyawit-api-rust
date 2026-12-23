//! A small `.proto` reader for collection Protobuf settings: enough of
//! proto2/proto3 to build descriptors for services without reflection —
//! package, imports, messages (nested, repeated, map, oneof), enums and
//! services with streaming flags. Options, extensions and custom
//! defaults are skipped; well-known imports resolve from the global pool.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use prost::Message as _;
use prost_reflect::DescriptorPool;
use prost_types::{
    DescriptorProto, EnumDescriptorProto, EnumValueDescriptorProto, FieldDescriptorProto,
    FileDescriptorProto, MethodDescriptorProto, OneofDescriptorProto, ServiceDescriptorProto,
    field_descriptor_proto::{Label, Type},
};

/// Builds a descriptor pool from `.proto` files (paths resolved against
/// `base_dir` when relative), following imports through `import_dirs`.
pub fn pool_from_proto_files(
    files: &[String],
    import_dirs: &[String],
    base_dir: Option<&Path>,
) -> Result<DescriptorPool, String> {
    let mut loaded: HashMap<PathBuf, FileDescriptorProto> = HashMap::new();
    let mut order: Vec<PathBuf> = Vec::new();
    for file in files {
        let path = resolve(file, import_dirs, base_dir)
            .ok_or_else(|| format!("proto file not found: {file}"))?;
        load(&path, import_dirs, base_dir, &mut loaded, &mut order)?;
    }
    // Resolve type names now that every file is known.
    let (known, enums) = known_types(&loaded);
    for proto in loaded.values_mut() {
        let package = proto.package.clone().unwrap_or_default();
        for message in &mut proto.message_type {
            resolve_message(message, &package, &known, &enums);
        }
        for service in &mut proto.service {
            for method in &mut service.method {
                if let Some(input) = &method.input_type {
                    method.input_type = Some(qualify(input, &package, &known));
                }
                if let Some(output) = &method.output_type {
                    method.output_type = Some(qualify(output, &package, &known));
                }
            }
        }
    }
    let mut pool = DescriptorPool::global();
    let mut pending: Vec<&FileDescriptorProto> =
        order.iter().filter_map(|p| loaded.get(p)).collect();
    while !pending.is_empty() {
        let mut progressed = false;
        let mut remaining = Vec::new();
        for proto in pending {
            match pool.decode_file_descriptor_proto(proto.encode_to_vec().as_slice()) {
                Ok(()) => progressed = true,
                Err(_) => remaining.push(proto),
            }
        }
        if !progressed {
            return Err(
                "the proto files could not be linked (a referenced type or import is missing)"
                    .to_owned(),
            );
        }
        pending = remaining;
    }
    Ok(pool)
}

fn resolve(file: &str, import_dirs: &[String], base_dir: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(file);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    if let Some(base) = base_dir {
        let candidate = base.join(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for dir in import_dirs {
        let dir_path = Path::new(dir);
        let joined = if dir_path.is_absolute() {
            dir_path.join(path)
        } else if let Some(base) = base_dir {
            base.join(dir_path).join(path)
        } else {
            dir_path.join(path)
        };
        if joined.is_file() {
            return Some(joined);
        }
    }
    path.is_file().then(|| path.to_path_buf())
}

fn load(
    path: &Path,
    import_dirs: &[String],
    base_dir: Option<&Path>,
    loaded: &mut HashMap<PathBuf, FileDescriptorProto>,
    order: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if loaded.contains_key(&canonical) {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let name = path.file_name().map_or_else(
        || "file.proto".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let proto = parse(&text, &name)?;
    let dependencies = proto.dependency.clone();
    loaded.insert(canonical.clone(), proto);
    order.push(canonical);
    for dependency in dependencies {
        if dependency.starts_with("google/protobuf/") {
            continue;
        }
        let parent = path.parent();
        let resolved = resolve(&dependency, import_dirs, parent.or(base_dir))
            .ok_or_else(|| format!("proto import not found: {dependency}"))?;
        load(&resolved, import_dirs, base_dir, loaded, order)?;
    }
    Ok(())
}

fn known_types(
    loaded: &HashMap<PathBuf, FileDescriptorProto>,
) -> (HashSet<String>, HashSet<String>) {
    fn walk(
        message: &DescriptorProto,
        prefix: &str,
        out: &mut HashSet<String>,
        enums: &mut HashSet<String>,
    ) {
        let full = if prefix.is_empty() {
            message.name.clone().unwrap_or_default()
        } else {
            format!("{prefix}.{}", message.name.clone().unwrap_or_default())
        };
        out.insert(full.clone());
        for nested in &message.nested_type {
            walk(nested, &full, out, enums);
        }
        for enumeration in &message.enum_type {
            let full_name = format!("{full}.{}", enumeration.name.clone().unwrap_or_default());
            enums.insert(full_name.clone());
            out.insert(full_name);
        }
    }
    let mut out = HashSet::new();
    let mut enums = HashSet::new();
    for proto in loaded.values() {
        let package = proto.package.clone().unwrap_or_default();
        for message in &proto.message_type {
            walk(message, &package, &mut out, &mut enums);
        }
        for enumeration in &proto.enum_type {
            let name = enumeration.name.clone().unwrap_or_default();
            let full_name = if package.is_empty() {
                name
            } else {
                format!("{package}.{name}")
            };
            enums.insert(full_name.clone());
            out.insert(full_name);
        }
    }
    (out, enums)
}

fn qualify(name: &str, package: &str, known: &HashSet<String>) -> String {
    let trimmed = name.trim_start_matches('.');
    if known.contains(trimmed) {
        return format!(".{trimmed}");
    }
    // Try progressively shorter package prefixes, then suffix match.
    let mut prefix = package.to_owned();
    loop {
        let candidate = if prefix.is_empty() {
            trimmed.to_owned()
        } else {
            format!("{prefix}.{trimmed}")
        };
        if known.contains(&candidate) {
            return format!(".{candidate}");
        }
        match prefix.rfind('.') {
            Some(index) => prefix.truncate(index),
            None => break,
        }
    }
    if let Some(found) = known.iter().find(|k| k.ends_with(&format!(".{trimmed}"))) {
        return format!(".{found}");
    }
    format!(".{trimmed}")
}

fn resolve_message(
    message: &mut DescriptorProto,
    prefix: &str,
    known: &HashSet<String>,
    enums: &HashSet<String>,
) {
    let full = if prefix.is_empty() {
        message.name.clone().unwrap_or_default()
    } else {
        format!("{prefix}.{}", message.name.clone().unwrap_or_default())
    };
    for field in &mut message.field {
        if let Some(type_name) = &field.type_name {
            field.type_name = Some(qualify(type_name, &full, known));
            // Enum vs message: descriptor linking needs the right kind.
            let bare = field.type_name.clone().unwrap_or_default();
            let bare = bare.trim_start_matches('.');
            if field.r#type == Some(Type::Message as i32) && enums.contains(bare) {
                field.r#type = Some(Type::Enum as i32);
            }
        }
    }
    for nested in &mut message.nested_type {
        resolve_message(nested, &full, known, enums);
    }
}

// ── Parser ───────────────────────────────────────────────────────────────────

struct Parser {
    tokens: Vec<String>,
    pos: usize,
}

pub fn parse(text: &str, file_name: &str) -> Result<FileDescriptorProto, String> {
    let mut parser = Parser {
        tokens: tokenize(text),
        pos: 0,
    };
    let mut proto = FileDescriptorProto {
        name: Some(file_name.to_owned()),
        syntax: Some("proto3".to_owned()),
        ..Default::default()
    };
    while let Some(token) = parser.peek() {
        match token.as_str() {
            "syntax" => {
                parser.next();
                parser.expect("=")?;
                proto.syntax = Some(
                    parser
                        .next()
                        .unwrap_or_default()
                        .trim_matches('"')
                        .to_owned(),
                );
                parser.expect(";")?;
            }
            "package" => {
                parser.next();
                proto.package = Some(parser.dotted_name());
                parser.expect(";")?;
            }
            "import" => {
                parser.next();
                if matches!(parser.peek().as_deref(), Some("public" | "weak")) {
                    parser.next();
                }
                let dependency = parser
                    .next()
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_owned();
                proto.dependency.push(dependency);
                parser.expect(";")?;
            }
            "option" => parser.skip_statement(),
            "message" => proto.message_type.push(parser.message()?),
            "enum" => proto.enum_type.push(parser.enumeration()?),
            "service" => proto.service.push(parser.service()?),
            ";" => {
                parser.next();
            }
            other => return Err(format!("unexpected '{other}' in {file_name}")),
        }
    }
    Ok(proto)
}

fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && bytes.get(i + 1) == Some(&'/') {
            while i < bytes.len() && bytes[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && bytes.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == '*' && bytes[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if c == '"' || c == '\'' {
            let quote = c;
            let mut value = String::new();
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                if bytes[i] == '\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                value.push(bytes[i]);
                i += 1;
            }
            i += 1;
            out.push(format!("\"{value}\""));
        } else if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' {
            let mut value = String::new();
            while i < bytes.len()
                && (bytes[i].is_alphanumeric() || matches!(bytes[i], '_' | '.' | '-'))
            {
                value.push(bytes[i]);
                i += 1;
            }
            out.push(value);
        } else {
            out.push(c.to_string());
            i += 1;
        }
    }
    out
}

impl Parser {
    fn peek(&self) -> Option<String> {
        self.tokens.get(self.pos).cloned()
    }

    fn next(&mut self) -> Option<String> {
        let token = self.peek();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn expect(&mut self, wanted: &str) -> Result<(), String> {
        match self.next() {
            Some(token) if token == wanted => Ok(()),
            other => Err(format!(
                "expected '{wanted}', found '{}'",
                other.unwrap_or_default()
            )),
        }
    }

    fn dotted_name(&mut self) -> String {
        let mut name = self.next().unwrap_or_default();
        while self.peek().as_deref() == Some(".") {
            self.next();
            name.push('.');
            name.push_str(&self.next().unwrap_or_default());
        }
        name.trim_start_matches('.').to_owned()
    }

    fn skip_statement(&mut self) {
        let mut depth = 0i32;
        while let Some(token) = self.next() {
            match token.as_str() {
                "{" | "[" | "(" => depth += 1,
                "}" | "]" | ")" => {
                    depth -= 1;
                    if depth <= 0 {
                        return;
                    }
                }
                ";" if depth == 0 => return,
                _ => {}
            }
        }
    }

    fn skip_block(&mut self) {
        if self.peek().as_deref() != Some("{") {
            self.skip_statement();
            return;
        }
        let mut depth = 0i32;
        while let Some(token) = self.next() {
            match token.as_str() {
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn message(&mut self) -> Result<DescriptorProto, String> {
        self.expect("message")?;
        let name = self.next().unwrap_or_default();
        self.expect("{")?;
        let mut message = DescriptorProto {
            name: Some(name),
            ..Default::default()
        };
        loop {
            let Some(token) = self.peek() else {
                return Err("unterminated message".to_owned());
            };
            match token.as_str() {
                "}" => {
                    self.next();
                    return Ok(message);
                }
                "message" => message.nested_type.push(self.message()?),
                "enum" => message.enum_type.push(self.enumeration()?),
                "oneof" => {
                    self.next();
                    let oneof_name = self.next().unwrap_or_default();
                    let index = i32::try_from(message.oneof_decl.len()).unwrap_or(0);
                    message.oneof_decl.push(OneofDescriptorProto {
                        name: Some(oneof_name),
                        options: None,
                    });
                    self.expect("{")?;
                    loop {
                        match self.peek().as_deref() {
                            Some("}") => {
                                self.next();
                                break;
                            }
                            Some("option") => self.skip_statement(),
                            Some(_) => {
                                let mut field = self.field()?;
                                field.oneof_index = Some(index);
                                field.proto3_optional = Some(true);
                                message.field.push(field);
                            }
                            None => return Err("unterminated oneof".to_owned()),
                        }
                    }
                }
                "reserved" | "option" | "extensions" => self.skip_statement(),
                "extend" => {
                    self.next();
                    let _ = self.dotted_name();
                    self.skip_block();
                }
                "map" => {
                    // map<key, value> name = N;
                    self.next();
                    self.expect("<")?;
                    let key_type = self.dotted_name();
                    self.expect(",")?;
                    let value_type = self.dotted_name();
                    self.expect(">")?;
                    let field_name = self.next().unwrap_or_default();
                    self.expect("=")?;
                    let number: i32 = self.next().unwrap_or_default().parse().unwrap_or(0);
                    self.skip_field_tail();
                    let entry_name = format!("{}Entry", pascal(&field_name));
                    let mut entry = DescriptorProto {
                        name: Some(entry_name.clone()),
                        options: Some(prost_types::MessageOptions {
                            map_entry: Some(true),
                            ..Default::default()
                        }),
                        ..Default::default()
                    };
                    entry.field.push(scalar_field("key", 1, &key_type));
                    entry.field.push(scalar_field("value", 2, &value_type));
                    message.nested_type.push(entry);
                    message.field.push(FieldDescriptorProto {
                        name: Some(field_name),
                        number: Some(number),
                        label: Some(Label::Repeated as i32),
                        r#type: Some(Type::Message as i32),
                        type_name: Some(entry_name),
                        ..Default::default()
                    });
                }
                ";" => {
                    self.next();
                }
                _ => message.field.push(self.field()?),
            }
        }
    }

    fn field(&mut self) -> Result<FieldDescriptorProto, String> {
        let mut label = Label::Optional;
        let mut proto3_optional = false;
        loop {
            match self.peek().as_deref() {
                Some("repeated") => {
                    label = Label::Repeated;
                    self.next();
                }
                Some("required") => {
                    label = Label::Required;
                    self.next();
                }
                Some("optional") => {
                    proto3_optional = true;
                    self.next();
                }
                _ => break,
            }
        }
        let type_name = self.dotted_name();
        let name = self.next().unwrap_or_default();
        self.expect("=")?;
        let number: i32 = self
            .next()
            .unwrap_or_default()
            .parse()
            .map_err(|_| format!("field {name} has no number"))?;
        self.skip_field_tail();
        let mut field = scalar_field(&name, number, &type_name);
        field.label = Some(label as i32);
        if proto3_optional {
            field.proto3_optional = Some(true);
        }
        Ok(field)
    }

    fn skip_field_tail(&mut self) {
        if self.peek().as_deref() == Some("[") {
            let mut depth = 0i32;
            while let Some(token) = self.next() {
                match token.as_str() {
                    "[" => depth += 1,
                    "]" => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.peek().as_deref() == Some(";") {
            self.next();
        }
    }

    fn enumeration(&mut self) -> Result<EnumDescriptorProto, String> {
        self.expect("enum")?;
        let name = self.next().unwrap_or_default();
        self.expect("{")?;
        let mut enumeration = EnumDescriptorProto {
            name: Some(name),
            ..Default::default()
        };
        loop {
            match self.peek().as_deref() {
                Some("}") => {
                    self.next();
                    return Ok(enumeration);
                }
                Some("option" | "reserved") => self.skip_statement(),
                Some(";") => {
                    self.next();
                }
                Some(_) => {
                    let value_name = self.next().unwrap_or_default();
                    self.expect("=")?;
                    let number: i32 = self.next().unwrap_or_default().parse().unwrap_or(0);
                    self.skip_field_tail();
                    enumeration.value.push(EnumValueDescriptorProto {
                        name: Some(value_name),
                        number: Some(number),
                        options: None,
                    });
                }
                None => return Err("unterminated enum".to_owned()),
            }
        }
    }

    fn service(&mut self) -> Result<ServiceDescriptorProto, String> {
        self.expect("service")?;
        let name = self.next().unwrap_or_default();
        self.expect("{")?;
        let mut service = ServiceDescriptorProto {
            name: Some(name),
            ..Default::default()
        };
        loop {
            match self.peek().as_deref() {
                Some("}") => {
                    self.next();
                    return Ok(service);
                }
                Some("rpc") => {
                    self.next();
                    let method_name = self.next().unwrap_or_default();
                    self.expect("(")?;
                    let client_streaming = if self.peek().as_deref() == Some("stream") {
                        self.next();
                        true
                    } else {
                        false
                    };
                    let input = self.dotted_name();
                    self.expect(")")?;
                    self.expect("returns")?;
                    self.expect("(")?;
                    let server_streaming = if self.peek().as_deref() == Some("stream") {
                        self.next();
                        true
                    } else {
                        false
                    };
                    let output = self.dotted_name();
                    self.expect(")")?;
                    if self.peek().as_deref() == Some("{") {
                        self.skip_block();
                    } else {
                        self.expect(";")?;
                    }
                    service.method.push(MethodDescriptorProto {
                        name: Some(method_name),
                        input_type: Some(input),
                        output_type: Some(output),
                        client_streaming: Some(client_streaming),
                        server_streaming: Some(server_streaming),
                        ..Default::default()
                    });
                }
                Some("option") => self.skip_statement(),
                Some(";") => {
                    self.next();
                }
                Some(other) => return Err(format!("unexpected '{other}' in service")),
                None => return Err("unterminated service".to_owned()),
            }
        }
    }
}

fn scalar_field(name: &str, number: i32, type_name: &str) -> FieldDescriptorProto {
    let scalar = match type_name {
        "double" => Some(Type::Double),
        "float" => Some(Type::Float),
        "int32" => Some(Type::Int32),
        "int64" => Some(Type::Int64),
        "uint32" => Some(Type::Uint32),
        "uint64" => Some(Type::Uint64),
        "sint32" => Some(Type::Sint32),
        "sint64" => Some(Type::Sint64),
        "fixed32" => Some(Type::Fixed32),
        "fixed64" => Some(Type::Fixed64),
        "sfixed32" => Some(Type::Sfixed32),
        "sfixed64" => Some(Type::Sfixed64),
        "bool" => Some(Type::Bool),
        "string" => Some(Type::String),
        "bytes" => Some(Type::Bytes),
        _ => None,
    };
    FieldDescriptorProto {
        name: Some(name.to_owned()),
        number: Some(number),
        label: Some(Label::Optional as i32),
        r#type: Some(scalar.unwrap_or(Type::Message) as i32),
        type_name: scalar.is_none().then(|| type_name.to_owned()),
        ..Default::default()
    }
}

fn pascal(name: &str) -> String {
    name.split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_service_and_links_it() {
        let dir = std::env::temp_dir().join(format!("nyawit-proto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("greeter.proto"),
            "syntax = \"proto3\";\npackage greet.v1;\n\
             message HelloRequest { string name = 1; repeated string tags = 2; map<string, int32> counts = 3; }\n\
             message HelloReply { string message = 1; }\n\
             service Greeter { rpc SayHello(HelloRequest) returns (HelloReply); \
             rpc Watch(HelloRequest) returns (stream HelloReply); }\n",
        )
        .unwrap();
        let pool = pool_from_proto_files(&["greeter.proto".to_owned()], &[], Some(&dir)).unwrap();
        let service = pool.get_service_by_name("greet.v1.Greeter").unwrap();
        assert_eq!(service.methods().count(), 2);
        let method = service.methods().next().unwrap();
        assert_eq!(method.input().full_name(), "greet.v1.HelloRequest");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
