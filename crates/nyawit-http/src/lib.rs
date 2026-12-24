//! Nyawit API's transport: [`ReqwestTransport`] sends resolved requests over
//! HTTP, decoding bodies itself so the wire headers and sizes survive, and
//! [`websocket`] drives WebSocket connections.

pub mod auth;
mod client;
mod error;
pub mod graphql_ws;
pub mod grpc;
pub mod large;
pub mod oauth;
pub mod proto;
mod redirect;
mod request;
mod response;
pub mod sse;
mod transport;
pub mod websocket;

pub use client::{
    ProxyMode, SharedCookieJar, TlsOptions, TlsPin, build_client_with, build_client_with_jar,
    build_client_with_proxy, try_build_client, try_build_client_for_request,
    try_build_client_with_jar, try_build_client_with_proxy, try_build_client_with_proxy_and_jar,
    try_build_direct_client_with_jar,
};
pub use nyawit_core::jwt::{make_jwt, make_jwt_at};
pub use oauth::{
    OAuthError, OAuthErrorKind, TokenResponse, derive_revocation_url, exchange_code,
    poll_device_token, refresh, refresh_classified, refresh_with_retry, request_device_code,
    revoke, revoke_token, run_browser_flow,
};
pub use transport::ReqwestTransport;
