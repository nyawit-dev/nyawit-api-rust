//! The app's services. Most now live in workspace crates; the re-exports keep
//! the `crate::services::*` paths stable.

pub mod files;
pub mod format;
pub mod grpc;
pub mod notifications;
pub mod pac;
pub mod runner;
pub mod source;
pub mod spreadsheet;
pub mod sse;

pub use nyawit_formats::{curl, import};
pub use nyawit_git::{repos, vcs};
pub use nyawit_http::websocket;
#[cfg(feature = "self-update")]
pub use nyawit_update as update;

pub mod http {
    pub use nyawit_http::*;

    use crate::domain::model::Request;
    use crate::domain::response::HttpResponse;

    /// A response, tagged with the tab that sent the request.
    #[derive(Debug, Clone)]
    pub struct HttpResult {
        pub tab_id: String,
        /// The environment active at the send. Its test scripts write there,
        /// whichever is active by the time the response lands.
        pub env_id: Option<String>,
        /// The request as sent, after the pre-request scripts' changes.
        pub request: Request,
        pub response: HttpResponse,
    }
}

pub mod storage {
    pub use nyawit_store::*;

    use crate::state::session::AppSession;

    pub fn load_session(store: &FileStore) -> Result<Option<AppSession>, String> {
        nyawit_store::load_session(store)
    }
}
