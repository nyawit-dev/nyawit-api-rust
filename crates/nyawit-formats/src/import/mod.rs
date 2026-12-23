//! Collection files in, collection files out: Postman, Bruno and
//! `OpenCollection`, OpenAPI/Swagger, HTTPie exports and Nyawit API's own
//! format, plus pasted HTTPie commands.

pub mod asyncapi;
pub mod bru;
pub mod bruno;
pub mod har;
pub mod httpie;
pub mod httpie_export;
pub mod insomnia;
pub mod openapi_export;
pub mod postman;
pub mod project;
mod registry;
pub mod swagger;
mod yaml;

pub use bruno::{export_yaml as bruno_export_yaml, export_yaml_with_environments};
pub use har::export as har_export;
pub use openapi_export::{export as openapi_export, export_yaml as openapi_export_yaml};
pub use project::{export_opencollection_tree, export_project, import_project};
pub use registry::{Confidence, FormatRegistry, Importer};

/// An OpenAPI/Swagger contract document (JSON or YAML) ready to check
/// exchanges against: the parse the CLI's `--contract` and the runner
/// dialog's contract picker share.
pub fn load_openapi_contract(text: &str) -> Result<nyawit_core::contract::OpenApiContract, String> {
    let value = yaml::to_json(text)
        .map_err(|e| format!("the contract is not readable JSON or YAML: {e}"))?;
    nyawit_core::contract::OpenApiContract::new(value)
}

use std::borrow::Cow;
use std::collections::BTreeMap;

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::{ImportedCollection, ImportedGroup};
use nyawit_core::secrets::strip_collection_secrets;
use serde::{Deserialize, Serialize};

/// The collections an import produced, the environments holding the
/// variables they use, and what it couldn't carry over, phrased for the
/// user.
#[derive(Debug, Clone, Default)]
pub struct ImportOutcome {
    pub collections: Vec<ImportedCollection>,
    /// New and inactive, e.g. a Postman collection's own variables.
    pub environments: Vec<AppEnvironment>,
    pub warnings: Vec<String>,
    /// The OpenAPI `operationId` each request was made from, by request id.
    pub operation_ids: BTreeMap<String, String>,
    /// Cookies the file carried (an Insomnia cookie jar), for the
    /// app's persistent jar.
    pub cookies: Vec<nyawit_core::cookies::Cookie>,
}

impl ImportOutcome {
    /// Logs every warning, past the few a summary has room for.
    pub fn log_warnings(&self) {
        for warning in &self.warnings {
            log::warn!("import: {warning}");
        }
    }
}

impl From<Vec<ImportedCollection>> for ImportOutcome {
    fn from(collections: Vec<ImportedCollection>) -> Self {
        Self {
            collections,
            ..Self::default()
        }
    }
}

/// What an export writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Whether credentials go in the file. Off by default, so a file made to
    /// be shared holds none: each bearer token, Basic password, API key
    /// value, JWT secret, Cookie auth string and cookie row value is written
    /// empty, as is the value of every credential header row
    /// ([`is_credential_name`](nyawit_core::secrets::is_credential_name))
    /// and of every source header naming no `{{variable}}`, and a URL's
    /// `user:password@` loses its password.
    /// `"basic_pass": "hunter2"` goes out as `""`, while a value that is only
    /// placeholders, like `"bearer_token": "{{token}}"`, is kept: it names
    /// where the secret is, not the secret. Credential-named params and
    /// query pairs are blanked the same way, and free-text fields (body,
    /// scripts, docs, examples) are masked by shape, so a login body's
    /// literal password does not ride along either.
    pub include_secrets: bool,
}

impl ExportOptions {
    /// `collection` as an export with these options writes it.
    pub(crate) fn apply(self, collection: &ImportedCollection) -> Cow<'_, ImportedCollection> {
        if self.include_secrets {
            return Cow::Borrowed(collection);
        }
        let mut shared = collection.clone();
        strip_collection_secrets(&mut shared);
        Cow::Owned(shared)
    }
}

#[derive(Deserialize)]
struct NativeCollectionFile {
    collection: Collection,
    #[serde(default)]
    requests: Vec<SavedRequest>,
    /// Absent in files written before collections had folders.
    #[serde(default)]
    groups: Vec<ImportedGroup>,
}

#[derive(Serialize)]
struct NativeCollectionRef<'a> {
    collection: &'a Collection,
    requests: &'a [SavedRequest],
    groups: &'a [ImportedGroup],
}

impl<'a> From<&'a ImportedCollection> for NativeCollectionRef<'a> {
    fn from(ic: &'a ImportedCollection) -> Self {
        Self {
            collection: &ic.collection,
            requests: &ic.requests,
            groups: &ic.groups,
        }
    }
}

/// One collection in Nyawit API's native format (YAML, `*.nyawit.yml`).
pub fn native_export(collection: &ImportedCollection, options: ExportOptions) -> String {
    let collection = options.apply(collection);
    // serde_yaml, not serde_yaml_bw: the bw emitter writes invalid YAML
    // for strings holding line separators and other exotic scalars.
    serde_yaml::to_string(&NativeCollectionRef::from(&*collection))
        .expect("plain data always serializes")
}

/// Every collection as one YAML sequence, which [`native_import`] reads back.
pub fn native_export_all(collections: &[ImportedCollection], options: ExportOptions) -> String {
    let collections: Vec<_> = collections.iter().map(|c| options.apply(c)).collect();
    let files: Vec<NativeCollectionRef<'_>> = collections.iter().map(|c| (&**c).into()).collect();
    serde_yaml::to_string(&files).expect("plain data always serializes")
}

/// A native collection file: one collection, or a sequence of them. YAML is
/// the native format; the legacy JSON files parse through the same YAML
/// reader (JSON is flow-style YAML), so old `*.nyawit.json` exports still
/// import.
pub fn native_import(text: &str) -> Result<Vec<ImportedCollection>, String> {
    let convert = |file: NativeCollectionFile| ImportedCollection {
        collection: file.collection,
        requests: file.requests,
        groups: file.groups,
    };
    let err = |e: String| format!("Not a Nyawit API collection: {e}");
    let value = match yaml::to_json(text) {
        Ok(value) => value,
        // serde_yaml_bw cannot read back some scalars serde_yaml writes
        // (line separators and friends); our own export must round-trip.
        // A budget refusal is never retried through the other parser.
        Err(e) if !e.contains("budget") => {
            serde_yaml::from_str(text).map_err(|e| err(e.to_string()))?
        }
        Err(e) => return Err(err(e)),
    };
    let files: Vec<NativeCollectionFile> = match value {
        serde_json::Value::Array(_) => {
            serde_json::from_value(value).map_err(|e| err(e.to_string()))?
        }
        serde_json::Value::Object(_) => {
            vec![serde_json::from_value(value).map_err(|e| err(e.to_string()))?]
        }
        _ => return Err(err("expected a collection object or list".to_owned())),
    };
    Ok(files.into_iter().map(convert).collect())
}

/// A collection file in any supported format: see [`FormatRegistry::import`].
pub fn import_collection(text: &str) -> Result<ImportOutcome, String> {
    FormatRegistry::standard().import(text)
}

/// [`import_collection`] without its warnings, which are logged instead.
pub fn import_collection_file(text: &str) -> Result<Vec<ImportedCollection>, String> {
    let outcome = import_collection(text)?;
    outcome.log_warnings();
    Ok(outcome.collections)
}

/// The kind of command a paste holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PastedCommand {
    Curl,
    Httpie,
    Other,
}

/// What a pasted or dropped text is, judged from its first few KB so it
/// stays cheap on megabyte pastes.
pub fn classify_pasted_command(input: &str) -> PastedCommand {
    if crate::curl::looks_like_command(input) {
        PastedCommand::Curl
    } else if httpie::is_httpie_command(input) {
        PastedCommand::Httpie
    } else {
        PastedCommand::Other
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    fn single_object_still_imports() {
        let json = r#"{"collection":{"id":"c1","name":"C","created_at":0}}"#;
        let back = native_import(json).expect("single-object form must import");
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].collection.id, "c1");
    }
}

#[cfg(test)]
mod collection_file_tests {
    use super::*;

    #[test]
    fn errors_come_from_the_format_the_file_resembles() {
        let broken_postman = r#"{"info": {"_postman_id": "x", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/"}, "item": 5}"#;
        let err = import_collection_file(broken_postman).unwrap_err();
        assert!(
            err.starts_with("This looks like a Postman collection"),
            "{err}"
        );

        let err = import_collection_file("hello").unwrap_err();
        assert!(err.starts_with("Not a Postman"), "{err}");
    }

    /// Windows Notepad and PowerShell 5 start UTF-8 files with a byte order
    /// mark.
    #[test]
    fn a_file_saved_with_a_byte_order_mark_imports() {
        let postman = r#"{"info": {"_postman_id": "x", "name": "P", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/"}, "item": []}"#;
        let native = r#"{"collection":{"id":"c1","name":"C","created_at":0}}"#;
        let openapi = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/a: {get: {}}}\n";
        for text in [postman, native, openapi] {
            let with_bom = format!("\u{feff}{text}");
            let names = |text: &str| {
                import_collection(text).map(|o| {
                    o.collections
                        .into_iter()
                        .map(|c| c.collection.name)
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(names(&with_bom), names(text), "{text}");
        }
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn pastes_are_classified_by_their_program() {
        assert_eq!(
            classify_pasted_command("$ curl https://x.io"),
            PastedCommand::Curl
        );
        assert_eq!(
            classify_pasted_command("HTTPS POST x.io a=1"),
            PastedCommand::Httpie
        );
        assert_eq!(classify_pasted_command("xh\tx.io"), PastedCommand::Httpie);
        assert_eq!(
            classify_pasted_command("https://x.io"),
            PastedCommand::Other
        );
        assert_eq!(classify_pasted_command("httpie"), PastedCommand::Other);
    }
}
