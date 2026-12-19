//! Pre-request and test scripts for Nyawit API, for the app and the CLI
//! alike.
//!
//! Scripts are JavaScript with Bruno's API — `bru`, `req`, `res`,
//! `test(name, fn)`, chai-style `expect`, `console.log` — run by `QuickJS`,
//! the engine Bruno's own sandbox runs. Declarative assertions (Bruno's
//! Assert tab) evaluate in the same context. Scripts in the legacy
//! nyawit-engine language (`set_env(...)`, `test(name, condition)`) still
//! run: a script carrying JavaScript/Bruno markers is JavaScript, one
//! without is tried as legacy first.

mod js;
mod legacy;

pub use js::Engine;
