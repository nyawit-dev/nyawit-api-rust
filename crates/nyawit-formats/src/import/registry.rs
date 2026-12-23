//! The collection-file importers, and picking the one a file is meant for.

use nyawit_core::text::head_capped;

use super::{
    ImportOutcome, asyncapi, bru, bruno, har, httpie_export, insomnia, native_import, postman,
    swagger,
};

/// Bytes of a file the importers look at to recognise it.
const SNIFF_BYTES: usize = 4096;

/// How sure an importer is that a file is in its format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    No,
    Possible,
    Certain,
}

/// A collection-file format.
pub trait Importer: Send + Sync {
    /// The format as the user knows it, e.g. "Postman collection".
    fn name(&self) -> &'static str;
    /// How sure this importer is, from the start of the file.
    fn sniff(&self, head: &str) -> Confidence;
    fn import(&self, text: &str) -> Result<ImportOutcome, String>;
}

/// The importers the app knows, tried most confident first.
pub struct FormatRegistry {
    importers: Vec<Box<dyn Importer>>,
}

impl FormatRegistry {
    /// Postman, Nyawit API, HTTPie exports, OpenAPI/Swagger, Bruno, `Insomnia`,
    /// `AsyncAPI` and HAR.
    pub fn standard() -> Self {
        Self {
            importers: vec![
                Box::new(Postman),
                Box::new(PostmanEnvironment),
                Box::new(Native),
                Box::new(HttpieExport),
                Box::new(OpenApi),
                Box::new(Bruno),
                Box::new(Bru),
                Box::new(Insomnia),
                Box::new(AsyncApi),
                Box::new(Har),
            ],
        }
    }

    /// This registry with `importer` added, tried after the existing ones
    /// when equally confident.
    #[must_use]
    pub fn with(mut self, importer: impl Importer + 'static) -> Self {
        self.importers.push(Box::new(importer));
        self
    }

    /// The importers in the order they are tried for `text`: most confident
    /// first, ties in registration order.
    pub fn ranked(&self, text: &str) -> Vec<(&dyn Importer, Confidence)> {
        let head = head_capped(text, SNIFF_BYTES);
        let mut ranked: Vec<(&dyn Importer, Confidence)> = self
            .importers
            .iter()
            .map(|importer| (importer.as_ref(), importer.sniff(head)))
            .collect();
        ranked.sort_by_key(|&(_, confidence)| std::cmp::Reverse(confidence));
        ranked
    }

    /// `text` imported by the first importer, most confident first, that can
    /// read it. Once one is certain of the file, the unsure ones aren't
    /// tried. When none can read it, the error comes from the format the file
    /// most resembles, so a broken Postman file says what is wrong with it
    /// rather than why it isn't OpenAPI. A leading byte order mark, as
    /// Windows editors write, is not part of the document.
    pub fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        self.import_with_format(text).map(|(_, outcome)| outcome)
    }

    /// [`Self::import`], and the name of the format that read `text`.
    pub fn import_with_format(&self, text: &str) -> Result<(&'static str, ImportOutcome), String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // Flow-style nesting past any real collection: the YAML scanner
        // is quadratic in it, so refuse before any importer sees it.
        if flow_nesting_too_deep(text) {
            return Err("Not a collection: the document is nested too deeply.".to_owned());
        }
        let ranked = self.ranked(text);
        let certain = ranked
            .first()
            .is_some_and(|&(_, confidence)| confidence == Confidence::Certain);
        let candidates = ranked
            .into_iter()
            .take_while(|&(_, confidence)| !certain || confidence == Confidence::Certain);
        let mut first_error = None;
        for (importer, confidence) in candidates {
            match importer.import(text) {
                Ok(outcome) => return Ok((importer.name(), outcome)),
                Err(e) if first_error.is_none() && confidence > Confidence::No => {
                    first_error = Some(format!("This looks like a {}, but {e}", importer.name()));
                }
                Err(_) => {}
            }
        }
        Err(first_error.unwrap_or_else(|| format!("Not a {}.", self.names())))
    }

    /// "A, B, C or D".
    fn names(&self) -> String {
        let names: Vec<&str> = self.importers.iter().map(|i| i.name()).collect();
        match names.split_last() {
            Some((last, [])) => (*last).to_owned(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => "known format".to_owned(),
        }
    }
}

/// Whether `{`/`[` nesting outside strings passes 256 levels — far past
/// any real collection (JSON itself stops at 128), and the point where
/// the YAML scanner's per-level cost turns quadratic.
fn flow_nesting_too_deep(text: &str) -> bool {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for &b in text.as_bytes() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if b == b'\\' && q == b'"' {
                    escaped = true;
                } else if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'{' | b'[' => {
                    depth += 1;
                    if depth > 256 {
                        return true;
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            },
        }
    }
    false
}

impl Default for FormatRegistry {
    fn default() -> Self {
        Self::standard()
    }
}

struct Postman;

impl Importer for Postman {
    fn name(&self) -> &'static str {
        "Postman collection"
    }

    fn sniff(&self, head: &str) -> Confidence {
        if head.contains("_postman_id") || head.contains("getpostman.com") {
            Confidence::Certain
        } else {
            Confidence::No
        }
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        postman::import(text)
    }
}

struct PostmanEnvironment;

impl Importer for PostmanEnvironment {
    fn name(&self) -> &'static str {
        "Postman environment"
    }

    fn sniff(&self, head: &str) -> Confidence {
        if head.contains("_postman_variable_scope") {
            Confidence::Certain
        } else if head.contains("\"values\"") && head.contains("\"key\"") {
            Confidence::Possible
        } else {
            Confidence::No
        }
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        postman::import_environment(text)
    }
}

struct Native;

impl Importer for Native {
    fn name(&self) -> &'static str {
        "Nyawit API collection"
    }

    fn sniff(&self, head: &str) -> Confidence {
        // Native files are YAML (`collection:`/`created_at:`); legacy JSON
        // exports carry the quoted spellings and still sniff the same way.
        let has_collection = head.contains("\"collection\"")
            || head
                .lines()
                .any(|line| line.trim_start_matches("- ").starts_with("collection:"));
        let has_created_at = head.contains("\"created_at\"") || head.contains("created_at:");
        match (has_collection, has_created_at) {
            (true, true) => Confidence::Certain,
            (true, false) => Confidence::Possible,
            (false, _) => Confidence::No,
        }
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        native_import(text).map(Into::into)
    }
}

struct HttpieExport;

impl Importer for HttpieExport {
    fn name(&self) -> &'static str {
        "HTTPie export"
    }

    fn sniff(&self, head: &str) -> Confidence {
        if head.contains("\"requests\"") && !head.contains("\"collection\"") {
            Confidence::Possible
        } else {
            Confidence::No
        }
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        httpie_export::import(text).map(Into::into)
    }
}

struct OpenApi;

impl Importer for OpenApi {
    fn name(&self) -> &'static str {
        "OpenAPI spec"
    }

    fn sniff(&self, head: &str) -> Confidence {
        let markers = ["\"openapi\"", "\"swagger\"", "openapi:", "swagger:"];
        if markers.iter().any(|m| head.contains(m)) {
            Confidence::Certain
        } else {
            Confidence::No
        }
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        swagger::import(text)
    }
}

struct Insomnia;

impl Importer for Insomnia {
    fn name(&self) -> &'static str {
        "Insomnia workspace"
    }

    fn sniff(&self, head: &str) -> Confidence {
        insomnia::sniff(head)
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        insomnia::import(text)
    }
}

struct AsyncApi;

impl Importer for AsyncApi {
    fn name(&self) -> &'static str {
        "AsyncAPI spec"
    }

    fn sniff(&self, head: &str) -> Confidence {
        asyncapi::sniff(head)
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        asyncapi::import(text)
    }
}

struct Har;

impl Importer for Har {
    fn name(&self) -> &'static str {
        "HAR file"
    }

    fn sniff(&self, head: &str) -> Confidence {
        har::sniff(head)
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        har::import(text)
    }
}

struct Bruno;

impl Importer for Bruno {
    fn name(&self) -> &'static str {
        "Bruno collection"
    }

    fn sniff(&self, head: &str) -> Confidence {
        bruno::sniff(head)
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        bruno::import(text)
    }
}

struct Bru;

impl Importer for Bru {
    fn name(&self) -> &'static str {
        "Bruno .bru file"
    }

    fn sniff(&self, head: &str) -> Confidence {
        bru::sniff(head)
    }

    fn import(&self, text: &str) -> Result<ImportOutcome, String> {
        bru::import(text)
    }
}

#[cfg(test)]
mod tests {
    use nyawit_testkit::{sample_collection, second_collection};

    use super::*;
    use crate::import::{ExportOptions, native_export_all};

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The importers sure of `text`, i.e. tied for the highest confidence.
    fn claimants(text: &str) -> Vec<&'static str> {
        let registry = FormatRegistry::standard();
        let ranked = registry.ranked(text);
        let top = ranked.first().map_or(Confidence::No, |&(_, c)| c);
        ranked
            .into_iter()
            .filter(|&(_, c)| c == top && c > Confidence::No)
            .map(|(importer, _)| importer.name())
            .collect()
    }

    #[test]
    fn every_fixture_is_claimed_by_exactly_one_importer() {
        let native = native_export_all(
            &[sample_collection(), second_collection()],
            ExportOptions::default(),
        );
        let httpie = r#"{"name": "API", "requests": [{"name": "Ping", "url": "https://x.io"}]}"#;
        let cases = [
            (fixture("postman-v2.0-users.json"), "Postman collection"),
            (
                fixture("postman-v2.1-storefront.json"),
                "Postman collection",
            ),
            (fixture("petstore-oas3.json"), "OpenAPI spec"),
            (fixture("petstore-swagger2.json"), "OpenAPI spec"),
            (fixture("storefront-oas3.json"), "OpenAPI spec"),
            (
                "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/a: {get: {}}}\n"
                    .to_owned(),
                "OpenAPI spec",
            ),
            (native, "Nyawit API collection"),
            (httpie.to_owned(), "HTTPie export"),
            (fixture("bruno-opencollection.yml"), "Bruno collection"),
            (fixture("insomnia-workspace.json"), "Insomnia workspace"),
            (fixture("har-sample.har"), "HAR file"),
        ];
        for (text, format) in cases {
            assert_eq!(claimants(&text), [format]);
            let read = FormatRegistry::standard().import_with_format(&text);
            assert_eq!(read.map(|(name, _)| name), Ok(format));
        }
    }

    #[test]
    fn an_openapi_generator_request_is_not_mistaken_for_a_spec() {
        let err = FormatRegistry::standard()
            .import(&fixture("openapi-generator-sample.json"))
            .unwrap_err();
        assert_eq!(
            err,
            "This looks like a OpenAPI spec, but not an OpenAPI or Swagger spec \
             (missing 'openapi' or 'swagger' key)"
        );
    }

    #[test]
    fn an_added_importer_is_tried_when_it_is_sure() {
        struct Lines;
        impl Importer for Lines {
            fn name(&self) -> &'static str {
                "line list"
            }
            fn sniff(&self, head: &str) -> Confidence {
                if head.starts_with("#lines") {
                    Confidence::Certain
                } else {
                    Confidence::No
                }
            }
            fn import(&self, text: &str) -> Result<ImportOutcome, String> {
                text.starts_with("#lines")
                    .then(ImportOutcome::default)
                    .ok_or_else(|| "no #lines header".to_owned())
            }
        }
        let registry = FormatRegistry::standard().with(Lines);
        assert!(registry.import("#lines\nGET https://x.io").is_ok());
        let err = registry.import("hello").unwrap_err();
        assert_eq!(
            err,
            "Not a Postman collection, Postman environment, Nyawit API collection, HTTPie export, OpenAPI spec, Bruno collection, Bruno .bru file, Insomnia workspace, AsyncAPI spec, HAR file or line list."
        );
    }
}
