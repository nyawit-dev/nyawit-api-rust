//! Nyawit API's domain model, the pure helpers every other crate shares, and
//! the ports the others implement: [`run::HttpTransport`],
//! [`script::ScriptHost`] and the [`store`] traits. Nothing here performs
//! I/O.

pub mod auth_sign;
pub mod contract;
pub mod cookies;
pub mod data_file;
pub mod domain;
pub mod jwt;
pub mod network;
pub mod oauth;
pub mod productivity;
pub mod response_tools;
pub mod retry;
pub mod run;
pub mod scenario;
pub mod script;
pub mod search;
pub mod secrets;
pub mod store;
pub mod template;
pub mod text;
pub mod time;
pub mod tools;
pub mod url;
