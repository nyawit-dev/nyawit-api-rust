//! Sandboxed WASM extension hooks (`auth` and `dynamic-variable`) for `nyawit-cli`.
//!
//! Only extensions enabled in the saved [`InstalledRegistry`], healthy on disk,
//! and whose recorded grant exactly matches their manifest permissions are ever
//! executed. `--safe-mode` disables all third-party extensions for the run.

use std::path::{Path, PathBuf};

use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::model::Request;
use nyawit_core::domain::request::KeyValue;
use nyawit_core::store::SessionStore;
use nyawit_extensions::{
    ExtensionKind, InstalledRegistry, Manifest, Permission, SignRequest, Variables,
    check_installed_payload, is_extension_quarantined, load_dynamic_var_from_dir,
    load_versioned_auth_from_dir,
};
use nyawit_store::FileStore;
use serde::Deserialize;

#[derive(Default)]
pub(crate) struct CliExtensions {
    extensions_dir: PathBuf,
    auth: Vec<(String, Vec<Permission>)>,
    dynamic_vars: Vec<(String, Vec<Permission>)>,
    /// Enabled auth/dynamic-variable extensions that cannot run
    /// (quarantined, corrupt, or wider than their grant). A send
    /// that would need them fails closed instead of going out
    /// unsigned or with a literal token.
    broken_auth: Vec<(String, String)>,
    broken_dynamic_vars: Vec<(String, String)>,
    safe_mode: bool,
}

#[derive(Default, Deserialize)]
struct SessionEnvelope {
    #[serde(default)]
    extension_ui: ExtUiEnvelope,
}

#[derive(Default, Deserialize)]
struct ExtUiEnvelope {
    #[serde(default)]
    installed: InstalledRegistry,
}

impl CliExtensions {
    pub(crate) fn load(data_dir: &Path, extensions_dir: Option<&Path>, safe_mode: bool) -> Self {
        let dir = extensions_dir.map_or_else(|| data_dir.join("extensions"), Path::to_path_buf);
        let Some(registry) = load_registry(data_dir) else {
            return Self {
                extensions_dir: dir,
                auth: Vec::new(),
                dynamic_vars: Vec::new(),
                broken_auth: Vec::new(),
                broken_dynamic_vars: Vec::new(),
                safe_mode,
            };
        };
        if safe_mode || registry.safe_mode() {
            return Self {
                extensions_dir: dir,
                auth: Vec::new(),
                dynamic_vars: Vec::new(),
                broken_auth: Vec::new(),
                broken_dynamic_vars: Vec::new(),
                safe_mode: true,
            };
        }
        Self::from_registry(dir, &registry, safe_mode)
    }

    fn from_registry(
        extensions_dir: PathBuf,
        registry: &InstalledRegistry,
        safe_mode: bool,
    ) -> Self {
        let mut auth = Vec::new();
        let mut dynamic_vars = Vec::new();
        let mut broken_auth = Vec::new();
        let mut broken_dynamic_vars = Vec::new();
        if safe_mode || registry.safe_mode() {
            return Self {
                extensions_dir,
                auth,
                dynamic_vars,
                broken_auth,
                broken_dynamic_vars,
                safe_mode: true,
            };
        }
        for record in registry.extensions() {
            if !record.enabled {
                continue;
            }
            let manifest =
                Manifest::from_path(&extensions_dir.join(&record.id).join("extension.toml")).ok();
            let carries = |kind: ExtensionKind| {
                manifest
                    .as_ref()
                    .is_some_and(|manifest| manifest.has_capability(kind))
                    || (manifest.is_none() && record.kind == kind)
            };
            let broken_reason = if is_extension_quarantined(&record.id) {
                Some("quarantined after repeated failures".to_owned())
            } else if let Some(reason) =
                check_installed_payload(&extensions_dir, record).corrupt_reason()
            {
                Some(reason.to_owned())
            } else {
                match &manifest {
                    None => Some("its manifest is missing or unreadable".to_owned()),
                    Some(manifest) if !record.manifest_within_grant(manifest) => Some(
                        "its manifest declares capabilities or permissions that were never granted"
                            .to_owned(),
                    ),
                    Some(_) => None,
                }
            };
            if let Some(reason) = broken_reason {
                if carries(ExtensionKind::Auth) {
                    broken_auth.push((record.id.clone(), reason.clone()));
                }
                if carries(ExtensionKind::DynamicVariable) {
                    broken_dynamic_vars.push((record.id.clone(), reason));
                }
                continue;
            }
            let Some(manifest) = manifest else {
                continue;
            };
            if manifest.has_capability(ExtensionKind::Auth) {
                auth.push((record.id.clone(), record.granted_permissions.clone()));
            }
            if manifest.has_capability(ExtensionKind::DynamicVariable) {
                dynamic_vars.push((record.id.clone(), record.granted_permissions.clone()));
            }
        }
        auth.sort_by(|a, b| a.0.cmp(&b.0));
        dynamic_vars.sort_by(|a, b| a.0.cmp(&b.0));
        broken_auth.sort_by(|a, b| a.0.cmp(&b.0));
        broken_dynamic_vars.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            extensions_dir,
            auth,
            dynamic_vars,
            broken_auth,
            broken_dynamic_vars,
            safe_mode: false,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.auth.is_empty()
            && self.dynamic_vars.is_empty()
            && self.broken_auth.is_empty()
            && self.broken_dynamic_vars.is_empty()
    }

    /// Resolve `{{$ext.<name>}}` / `{{$ext.<name>:arg1,arg2}}` tokens and sign
    /// `request` with all active `auth` extensions. Fail-closed on error.
    pub(crate) fn prepare_request(
        &self,
        request: &mut Request,
        env: &AppEnvironment,
    ) -> Result<(), String> {
        let has_token = request.url.contains("{{$ext.")
            || request.headers.iter().any(|h| h.value.contains("{{$ext."))
            || request.params.iter().any(|p| p.value.contains("{{$ext."))
            || request.body.text.contains("{{$ext.");
        if has_token && self.safe_mode {
            return Err(
                "request uses a {{$ext.…}} dynamic variable but safe mode disables extensions; nothing was sent"
                    .to_owned(),
            );
        }
        if has_token && let Some((id, reason)) = self.broken_dynamic_vars.first() {
            return Err(format!(
                "dynamic-variable extension {id} is enabled but cannot run ({reason}); nothing was sent"
            ));
        }
        if let Some((id, reason)) = self.broken_auth.first() {
            return Err(format!(
                "auth extension {id} is enabled but cannot run ({reason}); nothing was sent unsigned"
            ));
        }
        if self.is_empty() && !has_token {
            return Ok(());
        }
        let (variables, mut secrets) = env_to_variables_and_secrets(env);
        let resolved = request.resolve(Some(env));
        let (auth_secrets, credential_names) =
            nyawit_core::secrets::auth_secret_values(&resolved.auth);
        secrets.extend(auth_secrets);
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();

        if has_token {
            if self.dynamic_vars.is_empty() {
                return Err(
                    "request uses a {{$ext.…}} dynamic variable but no dynamic-variable extension is active; nothing was sent"
                        .to_owned(),
                );
            }
            self.apply_dynamic_vars(request, &variables)?;
        }
        if !self.auth.is_empty() {
            let mut headers = request
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
                .map(|h| (h.key.clone(), h.value.clone()))
                .collect::<Vec<_>>();
            let input = SignRequest {
                method: request.method.as_str().to_owned(),
                url: request.url.clone(),
                headers: headers.iter().cloned().collect(),
                credential_names,
            };
            for (id, granted) in &self.auth {
                let ext = load_versioned_auth_from_dir(&self.extensions_dir, id, granted)
                    .map_err(|e| format!("auth extension {id} failed to load: {e}"))?;
                let extra = ext
                    .sign_request(&input, &variables, &secret_refs)
                    .map_err(|e| format!("auth extension {id} failed: {e}"))?;
                for (name, value) in extra.headers {
                    if value.contains("{{") {
                        return Err(format!(
                            "auth extension {id} returned a {{{{variable}}}} placeholder in header {name:?}; nothing was sent"
                        ));
                    }
                    headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(&name));
                    request
                        .headers
                        .retain(|h| !h.key.eq_ignore_ascii_case(&name));
                    let mut kv = KeyValue::new_empty();
                    kv.key.clone_from(&name);
                    kv.value.clone_from(&value);
                    request.headers.push(kv);
                    headers.push((name, value));
                }
            }
        }
        Ok(())
    }

    fn apply_dynamic_vars(
        &self,
        request: &mut Request,
        variables: &Variables,
    ) -> Result<(), String> {
        let mut cache: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let mut expand = |text: &str| -> Result<String, String> {
            let mut out = text.to_owned();
            let mut search_from = 0usize;
            while let Some(rel) = out[search_from..].find("{{$ext.") {
                let start = search_from + rel;
                let Some(end_rel) = out[start..].find("}}") else {
                    break;
                };
                let end = start + end_rel;
                let spec = &out[start + "{{$ext.".len()..end];
                let (name, args) = match spec.split_once(':') {
                    Some((n, raw)) => (
                        n.trim(),
                        raw.split(',')
                            .map(|a| a.trim().to_owned())
                            .filter(|a| !a.is_empty())
                            .collect::<Vec<_>>(),
                    ),
                    None => (spec.trim(), Vec::new()),
                };
                let key = spec.to_owned();
                let value = if let Some(hit) = cache.get(&key) {
                    hit.clone()
                } else {
                    let mut resolved = None;
                    for (id, granted) in &self.dynamic_vars {
                        let ext = load_dynamic_var_from_dir(&self.extensions_dir, id, granted)
                            .map_err(|e| format!("dynamic-variable {id} failed to load: {e}"))?;
                        if let Ok(val) = ext.resolve_variable(name, &args, variables) {
                            resolved = Some(val);
                            break;
                        }
                    }
                    let val = resolved.ok_or_else(|| {
                        format!("no active dynamic-variable extension resolved {{{{$ext.{spec}}}}}")
                    })?;
                    cache.insert(key, val.clone());
                    val
                };
                out.replace_range(start..end + 2, &value);
                search_from = start + value.len();
            }
            Ok(out)
        };
        request.url = expand(&request.url)?;
        for h in &mut request.headers {
            h.value = expand(&h.value)?;
        }
        for param in &mut request.params {
            param.value = expand(&param.value)?;
        }
        request.body.text = expand(&request.body.text)?;
        Ok(())
    }
}

fn load_registry(data_dir: &Path) -> Option<InstalledRegistry> {
    let workspace_dir = if data_dir.join(nyawit_store::REGISTRY_FILE).is_file()
        || data_dir.join("workspaces.json").is_file()
    {
        nyawit_store::WorkspaceRegistry::load_or_create(data_dir)
            .ok()?
            .active_dir()
    } else {
        data_dir.to_path_buf()
    };
    let state_root = nyawit_store::bruno_workspace::state_dir_for(data_dir, &workspace_dir);
    let session = FileStore::open_with_state(&workspace_dir, &state_root)
        .and_then(|store| store.load_session::<SessionEnvelope>())
        .ok()
        .flatten()
        .or_else(|| {
            std::fs::read_to_string(workspace_dir.join(".nyawit/session.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
        })?;
    Some(session.extension_ui.installed)
}

fn env_to_variables_and_secrets(env: &AppEnvironment) -> (Variables, Vec<String>) {
    let mut vars = Variables::new();
    let mut secrets = Vec::new();
    for (name, value) in &env.variables {
        if env.var_secret(name)
            || !env.var_enabled(name)
            || nyawit_core::secrets::is_credential_name(name)
        {
            vars.mark_secret(name.clone());
            if !value.is_empty() {
                secrets.push(value.clone());
            }
        }
    }
    for (name, value) in &env.variables {
        if vars.is_secret(name) {
            continue;
        }
        let tainted = secrets.iter().any(|secret| {
            !secret.is_empty()
                && (value.contains(secret.as_str())
                    || ((value.contains('%') || value.contains('+'))
                        && nyawit_extensions::scrub_secret(value, secret) != *value))
        });
        if tainted {
            vars.mark_secret(name.clone());
        } else {
            vars.insert(name.clone(), value.clone());
        }
    }
    (vars, secrets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_mode_disables_all_cli_extensions() {
        let mut reg = InstalledRegistry::new();
        reg.enter_safe_mode();
        let exts = CliExtensions::from_registry(PathBuf::from("/nonexistent"), &reg, false);
        assert!(exts.is_empty());
        let exts_flag = CliExtensions::from_registry(
            PathBuf::from("/nonexistent"),
            &InstalledRegistry::new(),
            true,
        );
        assert!(exts_flag.is_empty());
    }

    fn request_with_token() -> Request {
        let mut request: Request =
            nyawit_core::domain::collection::SavedRequest::new_in("c".into(), "r".into()).into();
        request.url = "https://example.com/{{$ext.user_id}}".to_owned();
        request
    }

    fn empty_env() -> AppEnvironment {
        AppEnvironment {
            id: "env".to_owned(),
            name: "env".to_owned(),
            variables: std::collections::HashMap::new(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn dynamic_token_without_active_extension_fails_closed() {
        let exts = CliExtensions::from_registry(
            PathBuf::from("/nonexistent"),
            &InstalledRegistry::new(),
            false,
        );
        let mut request = request_with_token();
        let env = empty_env();
        assert!(
            exts.prepare_request(&mut request, &env).is_err(),
            "literal token must never be sent"
        );
        assert!(
            request.url.contains("{{$ext.user_id}}"),
            "unchanged on failure"
        );
    }

    #[test]
    fn dynamic_token_in_safe_mode_fails_closed() {
        let exts = CliExtensions::from_registry(
            PathBuf::from("/nonexistent"),
            &InstalledRegistry::new(),
            true,
        );
        let mut request = request_with_token();
        assert!(exts.prepare_request(&mut request, &empty_env()).is_err());
    }

    #[test]
    fn broken_enabled_auth_fails_closed_not_unsigned() {
        let mut registry = InstalledRegistry::new();
        registry
            .register(nyawit_extensions::InstalledExtension {
                id: "dev.example.auth".to_owned(),
                name: "Auth".to_owned(),
                kind: ExtensionKind::Auth,
                version: nyawit_extensions::Version::new(1, 0, 0),
                source: nyawit_extensions::InstallSource::Local,
                enabled: true,
                granted_permissions: vec![Permission::AuthSign],
                granted_capabilities: vec![ExtensionKind::Auth],
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            })
            .expect("register");
        // Payload folder does not exist: corrupt, so the send
        // must refuse rather than go out unsigned.
        let exts = CliExtensions::from_registry(PathBuf::from("/nonexistent"), &registry, false);
        assert_eq!(exts.broken_auth.len(), 1);
        let mut request = request_with_token();
        request.url = "https://example.com/".to_owned();
        assert!(exts.prepare_request(&mut request, &empty_env()).is_err());
    }
}
