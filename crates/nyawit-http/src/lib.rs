//! Nyawit API's transport: [`ReqwestTransport`] sends resolved requests over
//! HTTP, decoding bodies itself so the wire headers and sizes survive, and
//! [`websocket`] drives WebSocket connections.

mod auth;
mod client;
mod error;
pub mod grpc;
pub mod oauth;
mod redirect;
mod request;
mod response;
pub mod sse;
mod transport;
pub mod websocket;

pub use client::{
    TlsOptions, TlsPin, build_client_with, build_client_with_proxy, try_build_client,
    try_build_client_with_proxy,
};
pub use nyawit_core::jwt::{make_jwt, make_jwt_at};
pub use oauth::{
    OAuthError, OAuthErrorKind, TokenResponse, derive_revocation_url, exchange_code, refresh,
    refresh_classified, refresh_with_retry, revoke, run_browser_flow,
};
pub use transport::ReqwestTransport;
