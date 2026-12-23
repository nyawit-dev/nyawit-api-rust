//! The developer-tools dialog: JWT, Base64, timestamp, UUID, OpenAPI
//! generation and the GraphQL schema explorer on one tabbed card.
//! Transient chrome state, never persisted; outputs are recomputed on
//! every edit by `app::update::tools` from `nyawit_core::tools`.

use nyawit_core::domain::graphql_schema::GqlSchema;

/// One tab of the tools dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolsTab {
    Jwt,
    Base64,
    Timestamp,
    Uuid,
    OpenApi,
    GraphQl,
}

impl ToolsTab {
    pub const ALL: [ToolsTab; 6] = [
        ToolsTab::Jwt,
        ToolsTab::Base64,
        ToolsTab::Timestamp,
        ToolsTab::Uuid,
        ToolsTab::OpenApi,
        ToolsTab::GraphQl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ToolsTab::Jwt => "JWT",
            ToolsTab::Base64 => "Base64",
            ToolsTab::Timestamp => "Timestamp",
            ToolsTab::Uuid => "UUID",
            ToolsTab::OpenApi => "OpenAPI",
            ToolsTab::GraphQl => "GraphQL",
        }
    }
}

/// Which way the Base64 tab converts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base64Mode {
    Encode,
    Decode,
}

/// The open tools dialog.
#[derive(Debug, Clone)]
pub struct ToolsDialog {
    pub tab: ToolsTab,
    // JWT
    pub jwt_input: String,
    pub jwt_secret: String,
    pub jwt_output: String,
    pub jwt_error: Option<String>,
    // Base64
    pub base64_input: String,
    pub base64_mode: Base64Mode,
    pub base64_url_safe: bool,
    pub base64_output: String,
    pub base64_error: Option<String>,
    // Timestamp
    pub timestamp_input: String,
    pub timestamp_output: String,
    pub timestamp_error: Option<String>,
    // UUID
    pub uuid_generated: Vec<String>,
    pub uuid_input: String,
    pub uuid_output: String,
    // OpenAPI generation
    pub openapi_collection: Option<String>,
    pub openapi_json: bool,
    pub openapi_include_secrets: bool,
    pub openapi_preview: String,
    pub openapi_summary: String,
    // GraphQL explorer: the pasted introspection wins over the active
    // tab's fetched schema when both exist.
    pub gql_search: String,
    pub gql_selected_type: Option<String>,
    pub gql_schema: Option<GqlSchema>,
    pub gql_error: Option<String>,
    pub gql_snippet: String,
}

impl ToolsDialog {
    pub fn new(tab: ToolsTab) -> Self {
        Self {
            tab,
            jwt_input: String::new(),
            jwt_secret: String::new(),
            jwt_output: String::new(),
            jwt_error: None,
            base64_input: String::new(),
            base64_mode: Base64Mode::Encode,
            base64_url_safe: false,
            base64_output: String::new(),
            base64_error: None,
            timestamp_input: String::new(),
            timestamp_output: String::new(),
            timestamp_error: None,
            uuid_generated: Vec::new(),
            uuid_input: String::new(),
            uuid_output: String::new(),
            openapi_collection: None,
            openapi_json: false,
            openapi_include_secrets: false,
            openapi_preview: String::new(),
            openapi_summary: String::new(),
            gql_search: String::new(),
            gql_selected_type: None,
            gql_schema: None,
            gql_error: None,
            gql_snippet: String::new(),
        }
    }
}
